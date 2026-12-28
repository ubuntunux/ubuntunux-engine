//! Declarative `RenderGraph` & `RenderFeature` plugin architecture (`Phase 3` / `Phase 7-A`, `ADR-008` / `ADR-009`).

pub use crate::render_graph_types::*;
use crate::rhi::RenderError;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Default)]
pub struct PassBuilder {
    pub accesses: Vec<RgAccess>,
}

impl PassBuilder {
    pub fn read(&mut self, resource: RgResourceId, usage: RgUsage) {
        self.accesses.push(RgAccess { resource, usage });
    }

    pub fn write(&mut self, resource: RgResourceId, usage: RgUsage) {
        self.accesses.push(RgAccess { resource, usage });
    }
}

/// Modular rendering plugin node (`ADR-009`).
pub trait RenderFeature {
    fn id(&self) -> &'static str;
    fn enabled(&self) -> bool;
    fn set_enabled(&mut self, enabled: bool);
    fn declare_resources(&self, graph: &mut RenderGraph, builder: &mut PassBuilder);
    fn record_pass(&self, _pass_index: usize) -> &'static str {
        self.id()
    }
    fn record_gpu(
        &self,
        _ctx: &mut crate::rg_executor::RgPassExecContext<'_>,
    ) -> Result<(), RenderError> {
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RenderGraphCompileReport {
    pub execution_order: Vec<String>,
    pub culled_features: Vec<String>,
    pub barriers_synthesized: usize,
    pub transient_resources: usize,
    pub aliased_transient_count: usize,
    pub aliased_bytes_saved: u64,
    pub compile_time_us: f64,
    pub barriers: Vec<RgBarrier>,
}

pub struct CompiledRenderGraph {
    pub report: RenderGraphCompileReport,
    pub resources: Vec<RgResourceDesc>,
    pub pass_plans: Vec<CompiledPassPlan>,
    pub aliasing_plan: RgAliasingPlan,
    pub dual_res: DualResolutionConfig,
}

pub struct RenderGraph {
    resources: Vec<RgResourceDesc>,
    resource_by_name: BTreeMap<String, RgResourceId>,
    features: Vec<Box<dyn RenderFeature>>,
    dual_res: DualResolutionConfig,
}

impl Default for RenderGraph {
    fn default() -> Self {
        Self::new()
    }
}

impl RenderGraph {
    pub fn new() -> Self {
        Self {
            resources: Vec::new(),
            resource_by_name: BTreeMap::new(),
            features: Vec::new(),
            dual_res: DualResolutionConfig::default(),
        }
    }

    pub fn set_dual_resolution(&mut self, dual_res: DualResolutionConfig) {
        self.dual_res = dual_res;
    }

    pub fn dual_resolution(&self) -> DualResolutionConfig {
        self.dual_res
    }

    pub fn resolve_extent(&self, space: RgExtentSpace) -> (u32, u32, u32) {
        match space {
            RgExtentSpace::Internal => {
                let (w, h) = self.dual_res.internal_extent();
                (w, h, 1)
            }
            RgExtentSpace::InternalHalf => {
                let (w, h) = self.dual_res.internal_extent();
                ((w / 2).max(1), (h / 2).max(1), 1)
            }
            RgExtentSpace::Display => {
                let (w, h) = self.dual_res.display_extent();
                (w, h, 1)
            }
            RgExtentSpace::Fixed {
                width,
                height,
                depth_or_layers,
            } => (width.max(1), height.max(1), depth_or_layers.max(1)),
        }
    }

    pub fn get_or_create_resource(
        &mut self,
        name: &str,
        kind: RgResourceKind,
        width: u32,
        height: u32,
        transient: bool,
    ) -> RgResourceId {
        let format = match kind {
            RgResourceKind::DepthAttachment => RgFormat::D32Sfloat,
            RgResourceKind::MotionVector => RgFormat::Rg16Float,
            RgResourceKind::StorageBuffer | RgResourceKind::IndirectBuffer => RgFormat::Buffer,
            RgResourceKind::ColorAttachment | RgResourceKind::StorageImage => RgFormat::Rgba8Unorm,
        };
        let space = RgExtentSpace::Fixed {
            width: width.max(1),
            height: height.max(1),
            depth_or_layers: 1,
        };
        self.declare_image(name, kind, space, RgViewDim::D2, format, 1, transient)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn declare_image(
        &mut self,
        name: &str,
        kind: RgResourceKind,
        extent_space: RgExtentSpace,
        view_dim: RgViewDim,
        format: RgFormat,
        mip_levels: u32,
        transient: bool,
    ) -> RgResourceId {
        if let Some(&id) = self.resource_by_name.get(name) {
            return id;
        }
        let (width, height, depth_or_layers) = self.resolve_extent(extent_space);
        let id = RgResourceId(self.resources.len() as u32);
        self.resources.push(RgResourceDesc {
            id,
            name: name.to_owned(),
            kind,
            width,
            height,
            depth_or_layers: if view_dim == RgViewDim::Cube {
                6
            } else {
                depth_or_layers
            },
            mip_levels: mip_levels.max(1),
            view_dim,
            format,
            extent_space,
            transient,
        });
        self.resource_by_name.insert(name.to_owned(), id);
        id
    }

    pub fn declare_buffer(
        &mut self,
        name: &str,
        kind: RgResourceKind,
        byte_size: u32,
        transient: bool,
    ) -> RgResourceId {
        self.declare_image(
            name,
            kind,
            RgExtentSpace::Fixed {
                width: byte_size.max(1),
                height: 1,
                depth_or_layers: 1,
            },
            RgViewDim::D2,
            RgFormat::Buffer,
            1,
            transient,
        )
    }

    pub fn add_feature<F: RenderFeature + 'static>(&mut self, feature: F) {
        self.features.push(Box::new(feature));
    }

    pub fn features(&self) -> &[Box<dyn RenderFeature>] {
        &self.features
    }

    pub fn set_feature_enabled(&mut self, id: &str, enabled: bool) -> bool {
        for f in &mut self.features {
            if f.id() == id {
                f.set_enabled(enabled);
                return true;
            }
        }
        false
    }

    pub fn feature_count(&self) -> usize {
        self.features.len()
    }

    /// Compiles enabled features into deterministic execution plans, barriers, and aliasing slots.
    #[allow(clippy::disallowed_methods)]
    pub fn compile(&mut self) -> CompiledRenderGraph {
        let t0 = std::time::Instant::now();
        self.resources.clear();
        self.resource_by_name.clear();
        let mut execution_order = Vec::new();
        let mut culled_features = Vec::new();
        let mut pass_accesses: Vec<(String, Vec<RgAccess>)> = Vec::new();

        let features = std::mem::take(&mut self.features);
        for f in &features {
            if !f.enabled() {
                culled_features.push(f.id().to_owned());
                continue;
            }
            let mut builder = PassBuilder::default();
            f.declare_resources(self, &mut builder);
            execution_order.push(f.id().to_owned());
            pass_accesses.push((f.id().to_owned(), builder.accesses));
        }
        self.features = features;

        let mut first_pass: BTreeMap<RgResourceId, usize> = BTreeMap::new();
        let mut last_pass: BTreeMap<RgResourceId, usize> = BTreeMap::new();
        for (pass_idx, (_, accesses)) in pass_accesses.iter().enumerate() {
            for acc in accesses {
                first_pass.entry(acc.resource).or_insert(pass_idx);
                last_pass.insert(acc.resource, pass_idx);
            }
        }

        let aliasing_plan = build_aliasing_plan(&self.resources, &first_pass, &last_pass);
        let mut alias_reused_res: BTreeSet<RgResourceId> = BTreeSet::new();
        let mut seen_blocks: BTreeSet<usize> = BTreeSet::new();
        for slot in &aliasing_plan.slots {
            if !seen_blocks.insert(slot.block_index) {
                alias_reused_res.insert(slot.resource_id);
            }
        }

        let mut last_usage: BTreeMap<RgResourceId, RgUsage> = BTreeMap::new();
        let mut barriers = Vec::new();
        let mut pass_plans = Vec::with_capacity(pass_accesses.len());

        for (pass_idx, (pass_id, accesses)) in pass_accesses.iter().enumerate() {
            let mut seen_this_pass = BTreeSet::new();
            let mut pre_barriers = Vec::new();
            for acc in accesses {
                if !seen_this_pass.insert((acc.resource, acc.usage as u8)) {
                    continue;
                }
                let prev = last_usage.get(&acc.resource).copied();
                let is_alias_init = prev.is_none() && alias_reused_res.contains(&acc.resource);
                let needs_barrier = match prev {
                    Some(p) => p != acc.usage || p.is_write() || acc.usage.is_write(),
                    None => true,
                };
                if needs_barrier {
                    pre_barriers.push(CompiledPassBarrier {
                        resource: acc.resource,
                        old_usage: prev,
                        new_usage: acc.usage,
                        is_alias_init,
                    });
                }
                if let Some(p) = prev
                    && (p != acc.usage || p.is_write() || acc.usage.is_write())
                {
                    let res_name = self
                        .resources
                        .get(acc.resource.0 as usize)
                        .map(|r| r.name.clone())
                        .unwrap_or_else(|| format!("res_{}", acc.resource.0));
                    barriers.push(RgBarrier {
                        pass_id: pass_id.clone(),
                        resource_name: res_name,
                        from_stage: p.stage_name().to_owned(),
                        to_stage: acc.usage.stage_name().to_owned(),
                        old_layout: p.layout_name().to_owned(),
                        new_layout: acc.usage.layout_name().to_owned(),
                    });
                }
                last_usage.insert(acc.resource, acc.usage);
            }
            pass_plans.push(CompiledPassPlan {
                pass_index: pass_idx,
                feature_id: pass_id.clone(),
                pre_barriers,
                accesses: accesses.clone(),
            });
        }

        let transient_count = aliasing_plan.slots.len();
        let aliased_transient_count =
            transient_count.saturating_sub(aliasing_plan.block_sizes.len());
        let compile_time_us = t0.elapsed().as_secs_f64() * 1_000_000.0;

        CompiledRenderGraph {
            report: RenderGraphCompileReport {
                execution_order,
                culled_features,
                barriers_synthesized: barriers.len(),
                transient_resources: transient_count,
                aliased_transient_count,
                aliased_bytes_saved: aliasing_plan.saved_bytes,
                compile_time_us,
                barriers,
            },
            resources: self.resources.clone(),
            pass_plans,
            aliasing_plan,
            dual_res: self.dual_res,
        }
    }
}

fn build_aliasing_plan(
    resources: &[RgResourceDesc],
    first_pass: &BTreeMap<RgResourceId, usize>,
    last_pass: &BTreeMap<RgResourceId, usize>,
) -> RgAliasingPlan {
    let mut plan = RgAliasingPlan::default();
    let mut pack_group = |is_buffer: bool| {
        let mut items: Vec<(RgResourceId, usize, usize, u64)> = resources
            .iter()
            .filter(|r| r.transient && r.kind.is_buffer() == is_buffer)
            .filter_map(|r| {
                Some((
                    r.id,
                    *first_pass.get(&r.id)?,
                    *last_pass.get(&r.id)?,
                    r.estimated_bytes(),
                ))
            })
            .collect();
        items.sort_by_key(|&(_, s, e, _)| (s, e));
        let mut blocks: Vec<(usize, usize)> = Vec::new();
        for (res_id, start, end, bytes) in items {
            plan.unaliased_bytes = plan.unaliased_bytes.saturating_add(bytes);
            if let Some((blk_idx, last_end)) = blocks.iter_mut().find(|(_, pe)| *pe < start) {
                *last_end = end;
                let idx = *blk_idx;
                plan.block_sizes[idx] = plan.block_sizes[idx].max(bytes);
                plan.slots.push(RgAliasSlot {
                    block_index: idx,
                    resource_id: res_id,
                    first_pass: start,
                    last_pass: end,
                    size_bytes: bytes,
                });
            } else {
                let idx = plan.block_sizes.len();
                plan.block_sizes.push(bytes);
                blocks.push((idx, end));
                plan.slots.push(RgAliasSlot {
                    block_index: idx,
                    resource_id: res_id,
                    first_pass: start,
                    last_pass: end,
                    size_bytes: bytes,
                });
            }
        }
    };
    pack_group(false);
    pack_group(true);
    plan.aliased_bytes = plan.block_sizes.iter().copied().sum();
    plan.saved_bytes = plan.unaliased_bytes.saturating_sub(plan.aliased_bytes);
    plan
}
