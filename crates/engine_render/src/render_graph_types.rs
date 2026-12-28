//! Value types for the declarative `RenderGraph` (`Phase 3` / `Phase 7-A`, `ADR-008` / `ADR-009`).

use serde::{Deserialize, Serialize};

/// Dual-resolution configuration separating 3D internal render scale from native 1.0x display output.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct DualResolutionConfig {
    pub display_width: u32,
    pub display_height: u32,
    pub render_scale: f32,
}

impl Default for DualResolutionConfig {
    fn default() -> Self {
        Self {
            display_width: 1280,
            display_height: 720,
            render_scale: 1.0,
        }
    }
}

impl DualResolutionConfig {
    pub fn new(display_width: u32, display_height: u32, render_scale: f32) -> Self {
        Self {
            display_width: display_width.max(1),
            display_height: display_height.max(1),
            render_scale: render_scale.clamp(0.5, 1.0),
        }
    }

    pub fn display_extent(&self) -> (u32, u32) {
        (self.display_width.max(1), self.display_height.max(1))
    }

    pub fn internal_extent(&self) -> (u32, u32) {
        let s = self.render_scale.clamp(0.5, 1.0);
        let w = ((self.display_width.max(1) as f32) * s).round().max(1.0) as u32;
        let h = ((self.display_height.max(1) as f32) * s).round().max(1.0) as u32;
        (w, h)
    }

    /// Negative texture mip-LOD bias compensating for sub-native internal resolution (`log2(scale)`).
    pub fn mip_lod_bias(&self) -> f32 {
        let s = self.render_scale.clamp(0.5, 1.0);
        if (s - 1.0).abs() < 1e-4 {
            0.0
        } else {
            s.log2()
        }
    }

    pub fn is_scaled(&self) -> bool {
        let (iw, ih) = self.internal_extent();
        let (dw, dh) = self.display_extent();
        iw != dw || ih != dh
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RgExtentSpace {
    Internal,
    InternalHalf,
    Display,
    Fixed {
        width: u32,
        height: u32,
        depth_or_layers: u32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RgViewDim {
    D2,
    D2Array,
    D3,
    Cube,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RgFormat {
    Rgba8Srgb,
    Rgba8Unorm,
    Rgba16Float,
    Rg16Float,
    R32Float,
    D32Sfloat,
    Buffer,
}

impl RgFormat {
    pub fn bytes_per_pixel(self) -> u64 {
        match self {
            Self::Rgba8Srgb
            | Self::Rgba8Unorm
            | Self::Rg16Float
            | Self::R32Float
            | Self::D32Sfloat => 4,
            Self::Rgba16Float => 8,
            Self::Buffer => 1,
        }
    }
}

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

impl RgResourceKind {
    pub fn is_buffer(self) -> bool {
        matches!(self, Self::StorageBuffer | Self::IndirectBuffer)
    }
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
    TransferDst,
    BlitSrc,
    BlitDst,
    Present,
}

impl RgUsage {
    pub fn is_write(self) -> bool {
        matches!(
            self,
            Self::WriteColor
                | Self::WriteDepth
                | Self::WriteStorage
                | Self::TransferDst
                | Self::BlitDst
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
            Self::TransferSrc | Self::TransferDst | Self::BlitSrc | Self::BlitDst => "TRANSFER",
            Self::Present => "BOTTOM_OF_PIPE",
        }
    }

    pub fn layout_name(self) -> &'static str {
        match self {
            Self::ReadSampled => "SHADER_READ_ONLY_OPTIMAL",
            Self::ReadStorage | Self::WriteStorage => "GENERAL",
            Self::WriteColor => "COLOR_ATTACHMENT_OPTIMAL",
            Self::WriteDepth => "DEPTH_ATTACHMENT_OPTIMAL",
            Self::IndirectArgs | Self::TransferSrc | Self::BlitSrc => "TRANSFER_SRC_OPTIMAL",
            Self::TransferDst | Self::BlitDst => "TRANSFER_DST_OPTIMAL",
            Self::Present => "PRESENT_SRC_KHR",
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
    pub depth_or_layers: u32,
    pub mip_levels: u32,
    pub view_dim: RgViewDim,
    pub format: RgFormat,
    pub extent_space: RgExtentSpace,
    pub transient: bool,
}

impl RgResourceDesc {
    pub fn estimated_bytes(&self) -> u64 {
        let faces = match self.view_dim {
            RgViewDim::Cube => 6u64,
            _ => u64::from(self.depth_or_layers.max(1)),
        };
        let base = u64::from(self.width.max(1))
            * u64::from(self.height.max(1))
            * faces
            * self.format.bytes_per_pixel();
        if self.mip_levels > 1 {
            base + base / 3
        } else {
            base
        }
    }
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompiledPassBarrier {
    pub resource: RgResourceId,
    pub old_usage: Option<RgUsage>,
    pub new_usage: RgUsage,
    pub is_alias_init: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompiledPassPlan {
    pub pass_index: usize,
    pub feature_id: String,
    pub pre_barriers: Vec<CompiledPassBarrier>,
    pub accesses: Vec<RgAccess>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RgAliasSlot {
    pub block_index: usize,
    pub resource_id: RgResourceId,
    pub first_pass: usize,
    pub last_pass: usize,
    pub size_bytes: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RgAliasingPlan {
    pub unaliased_bytes: u64,
    pub aliased_bytes: u64,
    pub saved_bytes: u64,
    pub block_sizes: Vec<u64>,
    pub slots: Vec<RgAliasSlot>,
}
