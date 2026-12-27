//! Declarative `RenderGraph` & `RenderFeature` plugin architecture (`Phase 3`, `ADR-008` / `ADR-009`).
//!
//! Enables runtime pass toggling, sub-millisecond graph recompilation, automatic
//! `Synchronization2` barrier synthesis, and transient resource aliasing accounting.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct RgResourceId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RgResourceKind {
    ColorAttachment,
    DepthAttachment,
    MotionVector,
    StorageImage,
    StorageBuffer,
    IndirectBuffer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RgUsage {
    ReadSampled,
    ReadStorage,
    WriteColor,
    WriteDepth,
    WriteStorage,
    IndirectArgs,
    TransferSrc,
}

impl RgUsage {
    pub fn is_write(self) -> bool {
        matches!(
            self,
            Self::WriteColor | Self::WriteDepth | Self::WriteStorage
        )
    }

    pub fn stage_name(self) -> &'static str {
        match self {
            Self::ReadSampled => "FRAGMENT_SHADER|COMPUTE_SHADER",
            Self::ReadStorage => "COMPUTE_SHADER",
            Self::WriteColor => "COLOR_ATTACHMENT_OUTPUT",
            Self::WriteDepth => "EARLY_FRAGMENT_TESTS|LATE_FRAGMENT_TESTS",
            Self::WriteStorage => "COMPUTE_SHADER",
            Self::IndirectArgs => "DRAW_INDIRECT",
            Self::TransferSrc => "TRANSFER",
        }
    }

    pub fn layout_name(self) -> &'static str {
        match self {
            Self::ReadSampled => "SHADER_READ_ONLY_OPTIMAL",
            Self::ReadStorage | Self::WriteStorage => "GENERAL",
            Self::WriteColor => "COLOR_ATTACHMENT_OPTIMAL",
            Self::WriteDepth => "DEPTH_ATTACHMENT_OPTIMAL",
            Self::IndirectArgs | Self::TransferSrc => "TRANSFER_SRC_OPTIMAL",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RgResourceDesc {
    pub id: RgResourceId,
    pub name: String,
    pub kind: RgResourceKind,
    pub width: u32,
    pub height: u32,
    pub transient: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RgAccess {
    pub resource: RgResourceId,
    pub usage: RgUsage,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RgBarrier {
    pub pass_id: String,
    pub resource_name: String,
    pub from_stage: String,
    pub to_stage: String,
    pub old_layout: String,
    pub new_layout: String,
}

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
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RenderGraphCompileReport {
    pub execution_order: Vec<String>,
    pub culled_features: Vec<String>,
    pub barriers_synthesized: usize,
    pub transient_resources: usize,
    pub aliased_transient_count: usize,
    pub compile_time_us: f64,
    pub barriers: Vec<RgBarrier>,
}

pub struct CompiledRenderGraph {
    pub report: RenderGraphCompileReport,
    pub resources: Vec<RgResourceDesc>,
}

pub struct RenderGraph {
    resources: Vec<RgResourceDesc>,
    resource_by_name: BTreeMap<String, RgResourceId>,
    features: Vec<Box<dyn RenderFeature>>,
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
        if let Some(&id) = self.resource_by_name.get(name) {
            return id;
        }
        let id = RgResourceId(self.resources.len() as u32);
        self.resources.push(RgResourceDesc {
            id,
            name: name.to_owned(),
            kind,
            width,
            height,
            transient,
        });
        self.resource_by_name.insert(name.to_owned(), id);
        id
    }

    pub fn add_feature<F: RenderFeature + 'static>(&mut self, feature: F) {
        self.features.push(Box::new(feature));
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

    /// Compiles enabled features into deterministic execution order with `Synchronization2` barriers.
    #[allow(clippy::disallowed_methods)]
    pub fn compile(&mut self) -> CompiledRenderGraph {
        let t0 = std::time::Instant::now();
        self.resources.clear();
        self.resource_by_name.clear();
        let mut execution_order = Vec::new();
        let mut culled_features = Vec::new();
        let mut pass_accesses: Vec<(String, Vec<RgAccess>)> = Vec::new();

        // Take features temporarily so `declare_resources` can mutably register graph resources.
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

        let mut last_usage: BTreeMap<RgResourceId, RgUsage> = BTreeMap::new();
        let mut first_pass: BTreeMap<RgResourceId, usize> = BTreeMap::new();
        let mut last_pass: BTreeMap<RgResourceId, usize> = BTreeMap::new();
        let mut barriers = Vec::new();

        for (pass_idx, (pass_id, accesses)) in pass_accesses.iter().enumerate() {
            let mut seen_this_pass = BTreeSet::new();
            for acc in accesses {
                first_pass.entry(acc.resource).or_insert(pass_idx);
                last_pass.insert(acc.resource, pass_idx);
                if !seen_this_pass.insert((acc.resource, acc.usage as u8)) {
                    continue;
                }
                if let Some(&prev) = last_usage.get(&acc.resource)
                    && (prev != acc.usage || prev.is_write() || acc.usage.is_write())
                {
                    let res_name = self
                        .resources
                        .get(acc.resource.0 as usize)
                        .map(|r| r.name.clone())
                        .unwrap_or_else(|| format!("res_{}", acc.resource.0));
                    barriers.push(RgBarrier {
                        pass_id: pass_id.clone(),
                        resource_name: res_name,
                        from_stage: prev.stage_name().to_owned(),
                        to_stage: acc.usage.stage_name().to_owned(),
                        old_layout: prev.layout_name().to_owned(),
                        new_layout: acc.usage.layout_name().to_owned(),
                    });
                }
                last_usage.insert(acc.resource, acc.usage);
            }
        }

        // Count transient resources with non-overlapping lifetimes eligible for memory aliasing.
        let transients: Vec<(usize, usize)> = self
            .resources
            .iter()
            .filter(|r| r.transient)
            .filter_map(|r| Some((*first_pass.get(&r.id)?, *last_pass.get(&r.id)?)))
            .collect();
        let mut pool_ends: Vec<usize> = Vec::new();
        let mut sorted_lifetimes = transients.clone();
        sorted_lifetimes.sort_by_key(|&(start, end)| (start, end));
        for (start, end) in sorted_lifetimes {
            if let Some(slot) = pool_ends.iter_mut().find(|&&mut pe| pe < start) {
                *slot = end;
            } else {
                pool_ends.push(end);
            }
        }
        let aliased_transient_count = transients.len().saturating_sub(pool_ends.len());
        let compile_time_us = t0.elapsed().as_secs_f64() * 1_000_000.0;

        CompiledRenderGraph {
            report: RenderGraphCompileReport {
                execution_order,
                culled_features,
                barriers_synthesized: barriers.len(),
                transient_resources: transients.len(),
                aliased_transient_count,
                compile_time_us,
                barriers,
            },
            resources: self.resources.clone(),
        }
    }
}
