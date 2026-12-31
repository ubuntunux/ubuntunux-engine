use core_math::Aabb;
use core_schema::OffscreenRenderTelemetry;
use thiserror::Error;

/// Errors returned by the `engine_render` asset decoders and Vulkan 1.3 RHI.
#[derive(Debug, Error)]
pub enum RenderError {
    #[error("asset IO error: {0}")]
    AssetIo(#[from] core_schema::AssetIoError),
    #[error("mesh decode error for '{path}': {reason}")]
    MeshDecode { path: String, reason: String },
    #[error("texture decode error for '{path}': {reason}")]
    TextureDecode { path: String, reason: String },
    #[error("PNG encoding failed: {0}")]
    PngEncode(String),
    #[error("Vulkan error: {0}")]
    Vulkan(String),
    #[error("unsupported GPU feature or device: {0}")]
    UnsupportedDevice(String),
    #[error("renderer has no swapchain attached (created in headless mode)")]
    NoSwapchain,
    #[error("swapchain is out of date and requires resize")]
    SwapchainOutOfDate,
}

/// Packed 48-byte static mesh vertex layout matching `static_pbr.slang`.
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct StaticVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub tangent: [f32; 4],
}

impl StaticVertex {
    pub const BYTE_SIZE: usize = std::mem::size_of::<Self>();
}

/// Pure CPU static mesh decoded from glTF/GLB or procedural builders (LH Y-Up, `CLOCKWISE` front faces).
#[derive(Clone, Debug)]
pub struct CpuMeshData {
    pub name: String,
    pub vertices: Vec<StaticVertex>,
    pub indices: Vec<u32>,
    pub local_aabb: Aabb,
}

/// Supported uncompressed and block-compressed texture formats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextureFormat {
    R8Unorm,
    R32Float,
    Rgba8Unorm,
    Rgba8Srgb,
    Rgba16Float,
    Rgba32Float,
    Bc1RgbaUnorm,
    Bc1RgbaSrgb,
    Bc3RgbaUnorm,
    Bc3RgbaSrgb,
    Bc4RUnorm,
    Bc5RgUnorm,
    Bc7RgbaUnorm,
    Bc7RgbaSrgb,
}

impl TextureFormat {
    /// Returns `(block_width, block_height, bytes_per_block)`.
    pub fn block_info(self) -> (u32, u32, usize) {
        match self {
            Self::R8Unorm => (1, 1, 1),
            Self::R32Float | Self::Rgba8Unorm | Self::Rgba8Srgb => (1, 1, 4),
            Self::Rgba16Float => (1, 1, 8),
            Self::Rgba32Float => (1, 1, 16),
            Self::Bc1RgbaUnorm | Self::Bc1RgbaSrgb | Self::Bc4RUnorm => (4, 4, 8),
            Self::Bc3RgbaUnorm
            | Self::Bc3RgbaSrgb
            | Self::Bc5RgUnorm
            | Self::Bc7RgbaUnorm
            | Self::Bc7RgbaSrgb => (4, 4, 16),
        }
    }

    pub fn mip_byte_size(self, width: u32, height: u32) -> usize {
        let (bw, bh, block_bytes) = self.block_info();
        let blocks_x = width.max(1).div_ceil(bw) as usize;
        let blocks_y = height.max(1).div_ceil(bh) as usize;
        blocks_x * blocks_y * block_bytes
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MipSlice {
    pub level: u32,
    pub width: u32,
    pub height: u32,
    pub offset: usize,
    pub size: usize,
}

/// Pure CPU texture payload with explicit mip-level byte slices.
#[derive(Clone, Debug)]
pub struct CpuTextureData {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub format: TextureFormat,
    pub mips: Vec<MipSlice>,
    pub bytes: Vec<u8>,
}

/// Pure CPU 3D volume texture payload (e.g., precomputed atmosphere scattering or cloud noise).
#[derive(Clone, Debug)]
pub struct CpuTexture3dData {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub format: TextureFormat,
    pub bytes: Vec<u8>,
}

/// Compiled SPIR-V vertex/fragment pair consumed by `VkRenderer` (`ADR-002`).
#[derive(Clone, Debug)]
pub struct ShaderBinaryPair {
    pub vertex_spirv: Vec<u32>,
    pub vertex_entry: String,
    pub fragment_spirv: Vec<u32>,
    pub fragment_entry: String,
}

/// Material parameters bound via push constants in the Phase 0-B PBR pass.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MaterialParams {
    pub base_color_factor: [f32; 4],
    pub roughness: f32,
    pub metallic: f32,
    pub ambient_strength: f32,
}

impl Default for MaterialParams {
    fn default() -> Self {
        Self {
            base_color_factor: [1.0, 1.0, 1.0, 1.0],
            roughness: 0.55,
            metallic: 0.05,
            ambient_strength: 0.85,
        }
    }
}

/// Startup configuration for `VkRenderer`.
#[derive(Clone, Debug)]
pub struct RendererConfig {
    pub app_name: String,
    pub width: u32,
    pub height: u32,
    pub enable_validation: bool,
    pub prefer_discrete_gpu: bool,
    pub clear_color: [f32; 4],
}

impl Default for RendererConfig {
    fn default() -> Self {
        Self {
            app_name: "ubuntunux-engine".to_owned(),
            width: 1280,
            height: 720,
            enable_validation: true,
            prefer_discrete_gpu: true,
            clear_color: [0.07, 0.085, 0.11, 1.0],
        }
    }
}

/// In-memory output of a single offscreen render frame (zero filesystem IO).
#[derive(Clone, Debug)]
pub struct OffscreenFrameResult {
    pub png_bytes: Vec<u8>,
    pub telemetry: OffscreenRenderTelemetry,
}

/// Per-frame metrics emitted by windowed swapchain rendering.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowFrameMetrics {
    pub gpu_ms: f64,
    pub draw_count: usize,
    pub triangle_count: u64,
    pub validation_error_count: u32,
    pub validation_warning_count: u32,
    pub resized_needed: bool,
}
