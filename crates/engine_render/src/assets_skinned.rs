//! glTF 2.0 skinned mesh, skeleton, and shared/embedded animation decoder (`Phase 8-A`).
//!
//! Zero `unsafe`, consumes [`VirtualAssetIo`] only, applies similarity `F * M * F` RH→LH conversion.

use crate::assets::{decode_indices, load_gltf_buffers, read_accessor_bytes, read_f32_slice};
use crate::rhi::RenderError;
use crate::skinning::{MAX_SKIN_BONES, SkeletonAsset};
use core_math::{
    Aabb, Mat4, Quat, Transform, UnitQuat, Vec3, convert_gltf_bone_matrix_rh_to_lh,
    convert_gltf_bone_trs_rh_to_lh, convert_gltf_static_matrix_rh_to_lh, safe_normalize,
};
use core_schema::{
    AnimChannelDto, AnimClipData, AnimEventMarker, BoneDefDto, SkeletonData, VirtualAssetIo,
};
use nalgebra::{Matrix3, Vector4};
use serde::Deserialize;
use std::collections::BTreeMap;

/// Packed 72-byte skinned mesh vertex (positions/normals/tangents in LH Y-Up space).
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct SkinnedVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub tangent: [f32; 4],
    pub joints: [u16; 4],
    pub weights: [f32; 4],
}
const _: () = assert!(std::mem::size_of::<SkinnedVertex>() == 72);

/// Pure CPU skinned mesh + skeleton + optional embedded animations decoded from glTF.
#[derive(Clone, Debug)]
pub struct CpuSkinnedMeshData {
    pub name: String,
    pub vertices: Vec<SkinnedVertex>,
    pub indices: Vec<u32>,
    pub local_aabb: Aabb,
    pub has_tangents: bool,
    pub skeleton: SkeletonData,
    pub embedded_clips: Vec<AnimClipData>,
}

#[derive(Debug, Deserialize)]
struct AnimSidecarDto {
    #[serde(default)]
    clip_id: Option<String>,
    #[serde(default)]
    fps: Option<f32>,
    #[serde(default)]
    looping: Option<bool>,
    #[serde(default)]
    root_bone: Option<String>,
    #[serde(default)]
    markers: Vec<AnimEventMarker>,
}

fn is_upper_body_bone(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    ["spine", "chest", "neck", "head", "shoulder", "arm", "hand"]
        .iter()
        .any(|tok| lower.contains(tok))
}

fn node_local_transform_lh(node: &gltf::Node) -> Transform {
    let (t, r, s) = node.transform().decomposed();
    let q_rh = Quat::new(r[3], r[0], r[1], r[2]);
    let (lt, lq, ls) = convert_gltf_bone_trs_rh_to_lh(
        Vec3::new(t[0], t[1], t[2]),
        q_rh,
        Vec3::new(s[0], s[1], s[2]),
    );
    let uq = UnitQuat::try_new(lq, 1e-6).unwrap_or_else(UnitQuat::identity);
    Transform {
        position: lt,
        rotation: *uq,
        scale: ls,
    }
}

fn decode_joints_4(
    bytes: &[u8],
    data_type: gltf::accessor::DataType,
    vert_count: usize,
) -> Result<Vec<[u16; 4]>, String> {
    let mut out = Vec::with_capacity(vert_count);
    match data_type {
        gltf::accessor::DataType::U8 => {
            for c in bytes.chunks_exact(4).take(vert_count) {
                out.push([
                    u16::from(c[0]),
                    u16::from(c[1]),
                    u16::from(c[2]),
                    u16::from(c[3]),
                ]);
            }
        }
        gltf::accessor::DataType::U16 => {
            for c in bytes.chunks_exact(8).take(vert_count) {
                out.push([
                    u16::from_le_bytes([c[0], c[1]]),
                    u16::from_le_bytes([c[2], c[3]]),
                    u16::from_le_bytes([c[4], c[5]]),
                    u16::from_le_bytes([c[6], c[7]]),
                ]);
            }
        }
        other => return Err(format!("unsupported JOINTS_0 type {other:?}")),
    }
    Ok(out)
}

fn decode_weights_4(
    bytes: &[u8],
    data_type: gltf::accessor::DataType,
    vert_count: usize,
) -> Result<Vec<[f32; 4]>, String> {
    let mut out = Vec::with_capacity(vert_count);
    match data_type {
        gltf::accessor::DataType::F32 => {
            let fs = read_f32_slice(bytes);
            for c in fs.chunks_exact(4).take(vert_count) {
                let sum = c[0] + c[1] + c[2] + c[3];
                if sum > 1e-6 {
                    out.push([c[0] / sum, c[1] / sum, c[2] / sum, c[3] / sum]);
                } else {
                    out.push([1.0, 0.0, 0.0, 0.0]);
                }
            }
        }
        gltf::accessor::DataType::U8 => {
            for c in bytes.chunks_exact(4).take(vert_count) {
                let raw = [
                    c[0] as f32 / 255.0,
                    c[1] as f32 / 255.0,
                    c[2] as f32 / 255.0,
                    c[3] as f32 / 255.0,
                ];
                let sum = raw[0] + raw[1] + raw[2] + raw[3];
                if sum > 1e-6 {
                    out.push([raw[0] / sum, raw[1] / sum, raw[2] / sum, raw[3] / sum]);
                } else {
                    out.push([1.0, 0.0, 0.0, 0.0]);
                }
            }
        }
        gltf::accessor::DataType::U16 => {
            for c in bytes.chunks_exact(8).take(vert_count) {
                let raw = [
                    u16::from_le_bytes([c[0], c[1]]) as f32 / 65535.0,
                    u16::from_le_bytes([c[2], c[3]]) as f32 / 65535.0,
                    u16::from_le_bytes([c[4], c[5]]) as f32 / 65535.0,
                    u16::from_le_bytes([c[6], c[7]]) as f32 / 65535.0,
                ];
                let sum = raw[0] + raw[1] + raw[2] + raw[3];
                if sum > 1e-6 {
                    out.push([raw[0] / sum, raw[1] / sum, raw[2] / sum, raw[3] / sum]);
                } else {
                    out.push([1.0, 0.0, 0.0, 0.0]);
                }
            }
        }
        other => return Err(format!("unsupported WEIGHTS_0 type {other:?}")),
    }
    Ok(out)
}

fn decode_skeleton(
    gltf_obj: &gltf::Gltf,
    buffers: &[Vec<u8>],
    logical_path: &str,
) -> Result<SkeletonData, RenderError> {
    let skin = gltf_obj
        .skins()
        .next()
        .ok_or_else(|| RenderError::MeshDecode {
            path: logical_path.to_owned(),
            reason: "glTF file contains no skin".to_owned(),
        })?;
    let joint_nodes: Vec<gltf::Node> = skin.joints().take(MAX_SKIN_BONES).collect();
    let mut node_to_bone: BTreeMap<usize, usize> = BTreeMap::new();
    for (bi, node) in joint_nodes.iter().enumerate() {
        node_to_bone.insert(node.index(), bi);
    }

    let mut parent_by_node: BTreeMap<usize, usize> = BTreeMap::new();
    for node in gltf_obj.nodes() {
        for ch in node.children() {
            parent_by_node.insert(ch.index(), node.index());
        }
    }

    let ibms_rh: Vec<Mat4> = if let Some(acc) = skin.inverse_bind_matrices() {
        let raw = read_accessor_bytes(&acc, buffers, logical_path)?;
        let fs = read_f32_slice(&raw);
        fs.chunks_exact(16)
            .map(|m| {
                Mat4::from_columns(&[
                    Vector4::new(m[0], m[1], m[2], m[3]),
                    Vector4::new(m[4], m[5], m[6], m[7]),
                    Vector4::new(m[8], m[9], m[10], m[11]),
                    Vector4::new(m[12], m[13], m[14], m[15]),
                ])
            })
            .collect()
    } else {
        vec![Mat4::identity(); joint_nodes.len()]
    };

    let mut bones = Vec::with_capacity(joint_nodes.len());
    for (bi, node) in joint_nodes.iter().enumerate() {
        let name = node
            .name()
            .map(str::to_owned)
            .unwrap_or_else(|| format!("bone_{bi}"));
        let parent_index = parent_by_node
            .get(&node.index())
            .and_then(|p| node_to_bone.get(p).copied());
        let rest_local = node_local_transform_lh(node);
        let ibm_lh = ibms_rh
            .get(bi)
            .map(convert_gltf_bone_matrix_rh_to_lh)
            .unwrap_or_else(Mat4::identity);
        bones.push(BoneDefDto {
            is_upper_body: is_upper_body_bone(&name),
            name,
            parent_index,
            rest_local,
            inverse_bind: ibm_lh.data.0,
        });
    }

    Ok(SkeletonData {
        schema_version: 2,
        name: skin.name().unwrap_or(logical_path).to_owned(),
        bones,
    })
}

fn decode_animations_from_gltf(
    gltf_obj: &gltf::Gltf,
    buffers: &[Vec<u8>],
    logical_path: &str,
) -> Result<Vec<AnimClipData>, RenderError> {
    let mut clips = Vec::new();
    for (anim_idx, anim) in gltf_obj.animations().enumerate() {
        let mut by_bone: BTreeMap<String, AnimChannelDto> = BTreeMap::new();
        let mut max_time = 0.0_f32;
        for channel in anim.channels() {
            let target_node = channel.target().node();
            let bone_name = target_node
                .name()
                .map(str::to_owned)
                .unwrap_or_else(|| format!("node_{}", target_node.index()));
            let sampler = channel.sampler();
            let times = read_f32_slice(&read_accessor_bytes(
                &sampler.input(),
                buffers,
                logical_path,
            )?);
            if let Some(&last_t) = times.last() {
                max_time = max_time.max(last_t);
            }
            let values = read_f32_slice(&read_accessor_bytes(
                &sampler.output(),
                buffers,
                logical_path,
            )?);
            let entry = by_bone.entry(bone_name.clone()).or_insert(AnimChannelDto {
                bone_name,
                times_sec: Vec::new(),
                translations: Vec::new(),
                rotations_xyzw: Vec::new(),
                scales: Vec::new(),
            });
            if entry.times_sec.len() < times.len() {
                entry.times_sec = times;
            }
            match channel.target().property() {
                gltf::animation::Property::Translation => {
                    for c in values.chunks_exact(3) {
                        let (lt, _, _) = convert_gltf_bone_trs_rh_to_lh(
                            Vec3::new(c[0], c[1], c[2]),
                            Quat::identity(),
                            Vec3::new(1.0, 1.0, 1.0),
                        );
                        entry.translations.push([lt.x, lt.y, lt.z]);
                    }
                }
                gltf::animation::Property::Rotation => {
                    for c in values.chunks_exact(4) {
                        let q_rh = Quat::new(c[3], c[0], c[1], c[2]);
                        let (_, lq, _) = convert_gltf_bone_trs_rh_to_lh(
                            Vec3::zeros(),
                            q_rh,
                            Vec3::new(1.0, 1.0, 1.0),
                        );
                        let uq = UnitQuat::try_new(lq, 1e-6).unwrap_or_else(UnitQuat::identity);
                        let q = uq.into_inner();
                        entry.rotations_xyzw.push([q.i, q.j, q.k, q.w]);
                    }
                }
                gltf::animation::Property::Scale => {
                    for c in values.chunks_exact(3) {
                        entry.scales.push([c[0], c[1], c[2]]);
                    }
                }
                gltf::animation::Property::MorphTargetWeights => {}
            }
        }
        let clip_id = anim
            .name()
            .map(str::to_owned)
            .unwrap_or_else(|| format!("clip_{anim_idx}"));
        clips.push(AnimClipData {
            schema_version: 2,
            clip_id,
            duration_sec: max_time,
            fps: 60.0,
            looping: true,
            root_bone: Some("root".to_owned()),
            channels: by_bone.into_values().collect(),
            markers: Vec::new(),
        });
    }
    Ok(clips)
}

/// Loads a skinned glTF/GLB mesh (including `TANGENT`, `JOINTS_0`, `WEIGHTS_0`, `SkeletonData`,
/// and any embedded `animations`) strictly via [`VirtualAssetIo`].
pub fn load_gltf_skinned_mesh(
    io: &dyn VirtualAssetIo,
    logical_path: &str,
) -> Result<CpuSkinnedMeshData, RenderError> {
    let raw = io.read_bytes(logical_path)?;
    let gltf_obj = gltf::Gltf::from_slice(&raw).map_err(|err| RenderError::MeshDecode {
        path: logical_path.to_owned(),
        reason: err.to_string(),
    })?;
    let buffers = load_gltf_buffers(io, &gltf_obj, logical_path)?;
    let skeleton = decode_skeleton(&gltf_obj, &buffers, logical_path)?;
    let embedded_clips = decode_animations_from_gltf(&gltf_obj, &buffers, logical_path)?;

    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    let mut positions_for_aabb = Vec::new();
    let mut has_tangents = false;
    let world_lh = convert_gltf_static_matrix_rh_to_lh(&Mat4::identity());
    let upper = world_lh.fixed_view::<3, 3>(0, 0).into_owned();
    let normal_mat: Matrix3<f32> = upper
        .try_inverse()
        .map(|inv| inv.transpose())
        .unwrap_or(upper);

    for mesh in gltf_obj.meshes() {
        for primitive in mesh.primitives() {
            let pos_acc = primitive.get(&gltf::Semantic::Positions).ok_or_else(|| {
                RenderError::MeshDecode {
                    path: logical_path.to_owned(),
                    reason: "skinned primitive missing POSITION".to_owned(),
                }
            })?;
            let vert_count = pos_acc.count();
            let base_vertex = vertices.len() as u32;
            let pos_f = read_f32_slice(&read_accessor_bytes(&pos_acc, &buffers, logical_path)?);
            let normals = primitive
                .get(&gltf::Semantic::Normals)
                .map(|a| {
                    read_accessor_bytes(&a, &buffers, logical_path).map(|b| read_f32_slice(&b))
                })
                .transpose()?;
            let uvs = primitive
                .get(&gltf::Semantic::TexCoords(0))
                .map(|a| {
                    read_accessor_bytes(&a, &buffers, logical_path).map(|b| read_f32_slice(&b))
                })
                .transpose()?;
            let tangents = primitive
                .get(&gltf::Semantic::Tangents)
                .map(|a| {
                    has_tangents = true;
                    read_accessor_bytes(&a, &buffers, logical_path).map(|b| read_f32_slice(&b))
                })
                .transpose()?;
            let joints_acc = primitive.get(&gltf::Semantic::Joints(0)).ok_or_else(|| {
                RenderError::MeshDecode {
                    path: logical_path.to_owned(),
                    reason: "skinned primitive missing JOINTS_0".to_owned(),
                }
            })?;
            let weights_acc = primitive.get(&gltf::Semantic::Weights(0)).ok_or_else(|| {
                RenderError::MeshDecode {
                    path: logical_path.to_owned(),
                    reason: "skinned primitive missing WEIGHTS_0".to_owned(),
                }
            })?;
            let joints = decode_joints_4(
                &read_accessor_bytes(&joints_acc, &buffers, logical_path)?,
                joints_acc.data_type(),
                vert_count,
            )
            .map_err(|reason| RenderError::MeshDecode {
                path: logical_path.to_owned(),
                reason,
            })?;
            let weights = decode_weights_4(
                &read_accessor_bytes(&weights_acc, &buffers, logical_path)?,
                weights_acc.data_type(),
                vert_count,
            )
            .map_err(|reason| RenderError::MeshDecode {
                path: logical_path.to_owned(),
                reason,
            })?;

            for i in 0..vert_count {
                let p_lh = (world_lh
                    * Vector4::new(pos_f[i * 3], pos_f[i * 3 + 1], pos_f[i * 3 + 2], 1.0))
                .xyz();
                positions_for_aabb.push([p_lh.x, p_lh.y, p_lh.z]);
                let n_raw = normals
                    .as_ref()
                    .map(|ns| Vec3::new(ns[i * 3], ns[i * 3 + 1], ns[i * 3 + 2]))
                    .unwrap_or_else(|| Vec3::new(0.0, 1.0, 0.0));
                let n_lh = safe_normalize(&(normal_mat * n_raw));
                let uv = uvs
                    .as_ref()
                    .map(|t| [t[i * 2], t[i * 2 + 1]])
                    .unwrap_or([0.0, 0.0]);
                let tangent = tangents
                    .as_ref()
                    .map(|ts| {
                        let t_lh = safe_normalize(
                            &(upper * Vec3::new(ts[i * 4], ts[i * 4 + 1], ts[i * 4 + 2])),
                        );
                        [t_lh.x, t_lh.y, t_lh.z, ts[i * 4 + 3]]
                    })
                    .unwrap_or([1.0, 0.0, 0.0, 1.0]);
                vertices.push(SkinnedVertex {
                    position: [p_lh.x, p_lh.y, p_lh.z],
                    normal: [n_lh.x, n_lh.y, n_lh.z],
                    uv,
                    tangent,
                    joints: joints[i],
                    weights: weights[i],
                });
            }

            let raw_indices = if let Some(idx_acc) = primitive.indices() {
                decode_indices(
                    &read_accessor_bytes(&idx_acc, &buffers, logical_path)?,
                    idx_acc.data_type(),
                )
                .map_err(|reason| RenderError::MeshDecode {
                    path: logical_path.to_owned(),
                    reason,
                })?
            } else {
                (0..vert_count as u32).collect()
            };
            for tri in raw_indices.chunks_exact(3) {
                indices.push(base_vertex + tri[0]);
                indices.push(base_vertex + tri[2]);
                indices.push(base_vertex + tri[1]);
            }
        }
    }

    Ok(CpuSkinnedMeshData {
        name: logical_path.to_owned(),
        vertices,
        indices,
        local_aabb: Aabb::from_points(&positions_for_aabb),
        has_tangents,
        skeleton,
        embedded_clips,
    })
}

/// Loads split shared glTF animation clip(s) via [`VirtualAssetIo`], merging optional `.anim.json` sidecar metadata.
pub fn load_gltf_anim_clip(
    io: &dyn VirtualAssetIo,
    logical_path: &str,
    sidecar_meta_path: Option<&str>,
) -> Result<Vec<AnimClipData>, RenderError> {
    let raw = io.read_bytes(logical_path)?;
    let gltf_obj = gltf::Gltf::from_slice(&raw).map_err(|err| RenderError::MeshDecode {
        path: logical_path.to_owned(),
        reason: err.to_string(),
    })?;
    let buffers = load_gltf_buffers(io, &gltf_obj, logical_path)?;
    let mut clips = decode_animations_from_gltf(&gltf_obj, &buffers, logical_path)?;
    if let Some(meta_path) = sidecar_meta_path
        && io.exists(meta_path)
    {
        let meta_bytes = io.read_bytes(meta_path)?;
        let sidecar: AnimSidecarDto =
            serde_json::from_slice(&meta_bytes).map_err(|e| RenderError::MeshDecode {
                path: meta_path.to_owned(),
                reason: e.to_string(),
            })?;
        for clip in &mut clips {
            if let Some(ref cid) = sidecar.clip_id {
                clip.clip_id = cid.clone();
            }
            if let Some(fps) = sidecar.fps {
                clip.fps = fps;
            }
            if let Some(lp) = sidecar.looping {
                clip.looping = lp;
            }
            if sidecar.root_bone.is_some() {
                clip.root_bone = sidecar.root_bone.clone();
            }
            clip.markers = sidecar.markers.clone();
        }
    }
    Ok(clips)
}

/// Converts Layer 0 [`SkeletonData`] into `sim_kits::anim::SkeletonAsset`.
pub fn skeleton_data_to_asset(data: &SkeletonData) -> SkeletonAsset {
    SkeletonAsset::from_schema(data)
}
