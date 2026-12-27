//! Layer 3 asset & shader cooking pipeline (`engine_pipeline`).
//!
//! Phase 0-B implements dual-frontend SPIR-V shader compilation and `spirq`
//! reflection validation (`ADR-002`):
//! - Slang (`*.slang` via `slangc`) for new / world-surface shaders
//! - GLSL (`*.glsl`, `*.comp`, etc. via `glslangValidator`) for pass-independent compute/postfx

pub mod cook_shd;

#[cfg(test)]
mod tests {
    use super::cook_shd::*;
    use std::fs;
    use std::path::PathBuf;

    fn repo_shaders_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../shaders")
    }

    #[test]
    fn dual_frontend_slang_and_glsl_compile_and_reflect() {
        let report = verify_dual_frontend_shaders(&repo_shaders_dir())
            .expect("both slangc and glslangValidator must compile and pass spirq reflection");
        assert_eq!(report.toolchain.slangc_version, PINNED_SLANG_VERSION);
        assert_eq!(report.slang_vertex.entry_point, "vs_main");
        assert_eq!(report.slang_fragment.entry_point, "fs_main");
        assert_eq!(report.slang_vertex.push_constant_bytes, 96);
        assert_eq!(report.slang_fragment.push_constant_bytes, 96);
        assert!(report.pipeline_diagnostics.is_empty());

        // Set 0, binding 0 must be UBO; fragment set 0, binding 1 must be CombinedImageSampler.
        assert!(
            report
                .slang_vertex
                .descriptors
                .iter()
                .any(|d| d.set == 0 && d.binding == 0)
        );
        assert!(
            report
                .slang_fragment
                .descriptors
                .iter()
                .any(|d| d.set == 0 && d.binding == 1)
        );

        assert_eq!(report.glsl_compute.push_constant_bytes, 16);
        assert_eq!(report.glsl_compute.descriptors.len(), 2);
    }

    #[test]
    fn oversized_push_constant_is_rejected_by_reflection() {
        let tmp_glsl = std::env::temp_dir().join(format!(
            "ubuntunux_pc_overflow_test_{}.comp",
            std::process::id()
        ));
        let src = r#"#version 450
layout(local_size_x = 1, local_size_y = 1, local_size_z = 1) in;
layout(push_constant) uniform TooBig {
    mat4 a;
    mat4 b;
    vec4 c;
    vec4 d;
} pc;
void main() {
    float _x = pc.c.x + pc.d.y;
}
"#;
        fs::write(&tmp_glsl, src).unwrap();
        let res = compile_glsl(&tmp_glsl, Some(ShaderStage::Compute));
        let _ = fs::remove_file(&tmp_glsl);

        match res {
            Err(ShaderCookError::ValidationFailed { diagnostics, .. }) => {
                assert!(
                    diagnostics
                        .iter()
                        .any(|d| d.code == "SHADER_PUSH_CONSTANT_OVERFLOW"),
                    "expected SHADER_PUSH_CONSTANT_OVERFLOW, got {diagnostics:?}"
                );
            }
            other => panic!("expected ValidationFailed, got {other:?}"),
        }
    }
}
