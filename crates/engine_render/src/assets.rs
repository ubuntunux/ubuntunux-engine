use crate::rhi::{
    CpuMeshData, CpuTexture3dData, CpuTextureData, MipSlice, RenderError, StaticVertex,
    TextureFormat,
};
use core_math::{Aabb, Vec3, convert_gltf_static_matrix_rh_to_lh, safe_normalize};
use core_schema::VirtualAssetIo;
use ddsfile::{D3DFormat, Dds, DxgiFormat};
use nalgebra::{Matrix3, Matrix4, Vector4};
use std::io::Cursor;

fn parent_logical_dir(path: &str) -> &str {
    match path.rfind('/') {
        Some(idx) => &path[..idx],
        None => "",
    }
}

fn join_logical_path(dir: &str, child: &str) -> String {
    if dir.is_empty() {
        child.to_owned()
    } else {
        format!("{dir}/{child}")
    }
}

fn node_local_matrix(node: &gltf::Node) -> Matrix4<f32> {
    let m = node.transform().matrix();
    Matrix4::from_columns(&[
        Vector4::new(m[0][0], m[0][1], m[0][2], m[0][3]),
        Vector4::new(m[1][0], m[1][1], m[1][2], m[1][3]),
        Vector4::new(m[2][0], m[2][1], m[2][2], m[2][3]),
        Vector4::new(m[3][0], m[3][1], m[3][2], m[3][3]),
    ])
}

fn collect_mesh_nodes(
    node: &gltf::Node,
    parent_world: &Matrix4<f32>,
    out: &mut Vec<(usize, Matrix4<f32>)>,
) {
    let world = parent_world * node_local_matrix(node);
    if let Some(mesh) = node.mesh() {
        out.push((mesh.index(), world));
    }
    for child in node.children() {
        collect_mesh_nodes(&child, &world, out);
    }
}

pub(crate) fn load_gltf_buffers(
    io: &dyn VirtualAssetIo,
    gltf_obj: &gltf::Gltf,
    logical_path: &str,
) -> Result<Vec<Vec<u8>>, RenderError> {
    let dir = parent_logical_dir(logical_path);
    let mut buffers = Vec::with_capacity(gltf_obj.buffers().len());
    for buffer in gltf_obj.buffers() {
        match buffer.source() {
            gltf::buffer::Source::Bin => {
                let blob = gltf_obj
                    .blob
                    .clone()
                    .ok_or_else(|| RenderError::MeshDecode {
                        path: logical_path.to_owned(),
                        reason: "GLB buffer references missing binary chunk".to_owned(),
                    })?;
                buffers.push(blob);
            }
            gltf::buffer::Source::Uri(uri) => {
                let buf_path = join_logical_path(dir, uri);
                let data = io.read_bytes(&buf_path)?;
                buffers.push(data);
            }
        }
    }
    Ok(buffers)
}

pub(crate) fn read_accessor_bytes(
    accessor: &gltf::Accessor,
    buffers: &[Vec<u8>],
    logical_path: &str,
) -> Result<Vec<u8>, RenderError> {
    let view = accessor.view().ok_or_else(|| RenderError::MeshDecode {
        path: logical_path.to_owned(),
        reason: "sparse or bufferless glTF accessor is not supported".to_owned(),
    })?;
    let buf = buffers
        .get(view.buffer().index())
        .ok_or_else(|| RenderError::MeshDecode {
            path: logical_path.to_owned(),
            reason: format!("missing glTF buffer index {}", view.buffer().index()),
        })?;
    let elem_size = accessor.size();
    let stride = view.stride().unwrap_or(elem_size);
    let start = view.offset() + accessor.offset();
    let count = accessor.count();

    if count == 0 {
        return Ok(Vec::new());
    }
    let last_end = start + (count - 1) * stride + elem_size;
    if last_end > buf.len() {
        return Err(RenderError::MeshDecode {
            path: logical_path.to_owned(),
            reason: format!(
                "accessor slice {start}..{last_end} exceeds buffer len {}",
                buf.len()
            ),
        });
    }

    if stride == elem_size {
        Ok(buf[start..start + count * elem_size].to_vec())
    } else {
        let mut out = Vec::with_capacity(count * elem_size);
        for i in 0..count {
            let offset = start + i * stride;
            out.extend_from_slice(&buf[offset..offset + elem_size]);
        }
        Ok(out)
    }
}

pub(crate) fn read_f32_slice(bytes: &[u8]) -> Vec<f32> {
    bytes
        .chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

pub(crate) fn decode_indices(
    bytes: &[u8],
    data_type: gltf::accessor::DataType,
) -> Result<Vec<u32>, String> {
    match data_type {
        gltf::accessor::DataType::U8 => Ok(bytes.iter().map(|&v| u32::from(v)).collect()),
        gltf::accessor::DataType::U16 => Ok(bytes
            .chunks_exact(2)
            .map(|c| u32::from(u16::from_le_bytes([c[0], c[1]])))
            .collect()),
        gltf::accessor::DataType::U32 => Ok(bytes
            .chunks_exact(4)
            .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect()),
        other => Err(format!("unsupported index data type {other:?}")),
    }
}

/// Loads a static glTF/GLB mesh via [`VirtualAssetIo`], converting RH Y-Up to LH Y-Up
/// (`F * M`) and swapping triangle winding `(i0, i1, i2) -> (i0, i2, i1)` for `FrontFace::CLOCKWISE`.
pub fn load_gltf_static_mesh(
    io: &dyn VirtualAssetIo,
    logical_path: &str,
) -> Result<CpuMeshData, RenderError> {
    let raw = io.read_bytes(logical_path)?;
    let gltf_obj = gltf::Gltf::from_slice(&raw).map_err(|err| RenderError::MeshDecode {
        path: logical_path.to_owned(),
        reason: err.to_string(),
    })?;
    let buffers = load_gltf_buffers(io, &gltf_obj, logical_path)?;

    let mut mesh_nodes = Vec::new();
    let identity = Matrix4::identity();
    if let Some(scene) = gltf_obj
        .default_scene()
        .or_else(|| gltf_obj.scenes().next())
    {
        for node in scene.nodes() {
            collect_mesh_nodes(&node, &identity, &mut mesh_nodes);
        }
    }
    if mesh_nodes.is_empty() {
        for mesh in gltf_obj.meshes() {
            mesh_nodes.push((mesh.index(), identity));
        }
    }

    let meshes: Vec<gltf::Mesh> = gltf_obj.meshes().collect();
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    let mut positions_for_aabb = Vec::new();

    for (mesh_idx, world_rh) in mesh_nodes {
        let Some(mesh) = meshes.get(mesh_idx) else {
            continue;
        };
        let world_lh = convert_gltf_static_matrix_rh_to_lh(&world_rh);
        let upper = world_lh.fixed_view::<3, 3>(0, 0).into_owned();
        let normal_mat: Matrix3<f32> = upper
            .try_inverse()
            .map(|inv| inv.transpose())
            .unwrap_or(upper);

        for primitive in mesh.primitives() {
            let pos_acc = primitive.get(&gltf::Semantic::Positions).ok_or_else(|| {
                RenderError::MeshDecode {
                    path: logical_path.to_owned(),
                    reason: "primitive is missing POSITION attribute".to_owned(),
                }
            })?;
            let pos_floats =
                read_f32_slice(&read_accessor_bytes(&pos_acc, &buffers, logical_path)?);
            let vert_count = pos_acc.count();
            let base_vertex = vertices.len() as u32;

            let normals = primitive
                .get(&gltf::Semantic::Normals)
                .map(|acc| {
                    read_accessor_bytes(&acc, &buffers, logical_path).map(|b| read_f32_slice(&b))
                })
                .transpose()?;
            let uvs = primitive
                .get(&gltf::Semantic::TexCoords(0))
                .map(|acc| {
                    read_accessor_bytes(&acc, &buffers, logical_path).map(|b| read_f32_slice(&b))
                })
                .transpose()?;
            let tangents = primitive
                .get(&gltf::Semantic::Tangents)
                .map(|acc| {
                    read_accessor_bytes(&acc, &buffers, logical_path).map(|b| read_f32_slice(&b))
                })
                .transpose()?;

            for i in 0..vert_count {
                let px = pos_floats[i * 3];
                let py = pos_floats[i * 3 + 1];
                let pz = pos_floats[i * 3 + 2];
                let p_lh = (world_lh * Vector4::new(px, py, pz, 1.0)).xyz();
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
                        let t_rh = Vec3::new(ts[i * 4], ts[i * 4 + 1], ts[i * 4 + 2]);
                        let t_lh = safe_normalize(&(upper * t_rh));
                        [t_lh.x, t_lh.y, t_lh.z, ts[i * 4 + 3]]
                    })
                    .unwrap_or([1.0, 0.0, 0.0, 1.0]);

                vertices.push(StaticVertex {
                    position: [p_lh.x, p_lh.y, p_lh.z],
                    normal: [n_lh.x, n_lh.y, n_lh.z],
                    uv,
                    tangent,
                });
            }

            let raw_indices = if let Some(idx_acc) = primitive.indices() {
                let bytes = read_accessor_bytes(&idx_acc, &buffers, logical_path)?;
                decode_indices(&bytes, idx_acc.data_type()).map_err(|reason| {
                    RenderError::MeshDecode {
                        path: logical_path.to_owned(),
                        reason,
                    }
                })?
            } else {
                (0..vert_count as u32).collect()
            };

            for tri in raw_indices.chunks_exact(3) {
                // Swap (i1, i2) because F = diag(1, 1, -1, 1) flips handedness.
                indices.push(base_vertex + tri[0]);
                indices.push(base_vertex + tri[2]);
                indices.push(base_vertex + tri[1]);
            }
        }
    }

    if vertices.is_empty() || indices.is_empty() {
        return Err(RenderError::MeshDecode {
            path: logical_path.to_owned(),
            reason: "mesh contains no renderable geometry".to_owned(),
        });
    }

    Ok(CpuMeshData {
        name: logical_path.to_owned(),
        vertices,
        indices,
        local_aabb: Aabb::from_points(&positions_for_aabb),
    })
}

fn map_dds_format(dds: &Dds, srgb_hint: bool) -> Result<TextureFormat, String> {
    if let Some(dxgi) = dds.get_dxgi_format() {
        let fmt = match dxgi {
            DxgiFormat::BC1_UNorm => {
                if srgb_hint {
                    TextureFormat::Bc1RgbaSrgb
                } else {
                    TextureFormat::Bc1RgbaUnorm
                }
            }
            DxgiFormat::BC1_UNorm_sRGB => TextureFormat::Bc1RgbaSrgb,
            DxgiFormat::BC3_UNorm => {
                if srgb_hint {
                    TextureFormat::Bc3RgbaSrgb
                } else {
                    TextureFormat::Bc3RgbaUnorm
                }
            }
            DxgiFormat::BC3_UNorm_sRGB => TextureFormat::Bc3RgbaSrgb,
            DxgiFormat::BC4_UNorm => TextureFormat::Bc4RUnorm,
            DxgiFormat::BC5_UNorm => TextureFormat::Bc5RgUnorm,
            DxgiFormat::BC7_UNorm => {
                if srgb_hint {
                    TextureFormat::Bc7RgbaSrgb
                } else {
                    TextureFormat::Bc7RgbaUnorm
                }
            }
            DxgiFormat::BC7_UNorm_sRGB => TextureFormat::Bc7RgbaSrgb,
            DxgiFormat::R8G8B8A8_UNorm => {
                if srgb_hint {
                    TextureFormat::Rgba8Srgb
                } else {
                    TextureFormat::Rgba8Unorm
                }
            }
            DxgiFormat::R8G8B8A8_UNorm_sRGB => TextureFormat::Rgba8Srgb,
            DxgiFormat::R8_UNorm => TextureFormat::R8Unorm,
            DxgiFormat::R32_Float => TextureFormat::R32Float,
            DxgiFormat::R16G16B16A16_Float => TextureFormat::Rgba16Float,
            DxgiFormat::R32G32B32A32_Float => TextureFormat::Rgba32Float,
            other => return Err(format!("unsupported DXGI format {other:?}")),
        };
        return Ok(fmt);
    }

    if let Some(d3d) = dds.get_d3d_format() {
        let fmt = match d3d {
            D3DFormat::DXT1 => {
                if srgb_hint {
                    TextureFormat::Bc1RgbaSrgb
                } else {
                    TextureFormat::Bc1RgbaUnorm
                }
            }
            D3DFormat::DXT5 => {
                if srgb_hint {
                    TextureFormat::Bc3RgbaSrgb
                } else {
                    TextureFormat::Bc3RgbaUnorm
                }
            }
            D3DFormat::A8B8G8R8 => {
                if srgb_hint {
                    TextureFormat::Rgba8Srgb
                } else {
                    TextureFormat::Rgba8Unorm
                }
            }
            other => return Err(format!("unsupported D3D format {other:?}")),
        };
        return Ok(fmt);
    }

    Err("DDS header specifies neither DXGI nor D3D format".to_owned())
}

/// Loads a DDS texture (BC1/BC3/BC4/BC5/BC7/RGBA8 with mip chain) via [`VirtualAssetIo`].
///
/// When `srgb_hint` is `true`, diffuse UNorm formats (`BC1`, `BC3`, `BC7`, `RGBA8`) are
/// upgraded to sRGB sampling so linear PBR shaders decode albedo accurately.
pub fn load_dds_texture(
    io: &dyn VirtualAssetIo,
    logical_path: &str,
    srgb_hint: bool,
) -> Result<CpuTextureData, RenderError> {
    let raw = io.read_bytes(logical_path)?;
    let dds = Dds::read(&mut Cursor::new(&raw)).map_err(|err| RenderError::TextureDecode {
        path: logical_path.to_owned(),
        reason: err.to_string(),
    })?;

    let width = dds.get_width();
    let height = dds.get_height();
    let format = map_dds_format(&dds, srgb_hint).map_err(|reason| RenderError::TextureDecode {
        path: logical_path.to_owned(),
        reason,
    })?;
    let mip_count = dds.get_num_mipmap_levels().max(1);
    let data = dds.get_data(0).map_err(|err| RenderError::TextureDecode {
        path: logical_path.to_owned(),
        reason: err.to_string(),
    })?;

    let mut mips = Vec::with_capacity(mip_count as usize);
    let mut offset = 0usize;
    let mut mip_w = width;
    let mut mip_h = height;
    for level in 0..mip_count {
        let size = format.mip_byte_size(mip_w, mip_h);
        if offset + size > data.len() {
            break;
        }
        mips.push(MipSlice {
            level,
            width: mip_w,
            height: mip_h,
            offset,
            size,
        });
        offset += size;
        mip_w = (mip_w / 2).max(1);
        mip_h = (mip_h / 2).max(1);
    }

    if mips.is_empty() {
        return Err(RenderError::TextureDecode {
            path: logical_path.to_owned(),
            reason: "DDS payload is smaller than mip level 0".to_owned(),
        });
    }

    Ok(CpuTextureData {
        name: logical_path.to_owned(),
        width,
        height,
        format,
        mips,
        bytes: data.to_vec(),
    })
}

/// Loads an uncompressed DX10 3D volume `.dds` texture via [`VirtualAssetIo`].
pub fn load_dds_texture_3d(
    io: &dyn VirtualAssetIo,
    logical_path: &str,
) -> Result<CpuTexture3dData, RenderError> {
    let raw = io.read_bytes(logical_path)?;
    let dds = Dds::read(&mut Cursor::new(&raw)).map_err(|err| RenderError::TextureDecode {
        path: logical_path.to_owned(),
        reason: err.to_string(),
    })?;
    let width = dds.get_width().max(1);
    let height = dds.get_height().max(1);
    let depth = dds.get_depth().max(1);
    let format = map_dds_format(&dds, false).map_err(|reason| RenderError::TextureDecode {
        path: logical_path.to_owned(),
        reason,
    })?;
    let (_, _, bpp) = format.block_info();
    let expected = (width as usize) * (height as usize) * (depth as usize) * bpp;
    let data = dds.get_data(0).map_err(|err| RenderError::TextureDecode {
        path: logical_path.to_owned(),
        reason: err.to_string(),
    })?;
    if data.len() < expected {
        return Err(RenderError::TextureDecode {
            path: logical_path.to_owned(),
            reason: format!(
                "3D DDS payload too small: got {} bytes, expected at least {expected}",
                data.len()
            ),
        });
    }
    Ok(CpuTexture3dData {
        name: logical_path.to_owned(),
        width,
        height,
        depth,
        format,
        bytes: data[..expected].to_vec(),
    })
}

/// Packs StoneAge `R32_SFLOAT` `cloud_3d.dds` into `R` and `noise_3d.dds` into `G`
/// of an `R8G8B8A8_UNORM` 3D volume matching `atmo_deferred_composite.comp`'s `.r`/`.g` reads.
pub fn pack_cloud_and_noise_3d_rgba8(
    cloud_r32: &CpuTexture3dData,
    noise_r32: &CpuTexture3dData,
) -> Result<CpuTexture3dData, RenderError> {
    if cloud_r32.format != TextureFormat::R32Float || noise_r32.format != TextureFormat::R32Float {
        return Err(RenderError::TextureDecode {
            path: "cloud_noise_3d".to_owned(),
            reason: "expected R32_FLOAT inputs for cloud/noise 3D packing".to_owned(),
        });
    }
    if cloud_r32.width != noise_r32.width
        || cloud_r32.height != noise_r32.height
        || cloud_r32.depth != noise_r32.depth
    {
        return Err(RenderError::TextureDecode {
            path: "cloud_noise_3d".to_owned(),
            reason: "cloud_3d and noise_3d dimensions do not match".to_owned(),
        });
    }
    let voxel_count =
        (cloud_r32.width as usize) * (cloud_r32.height as usize) * (cloud_r32.depth as usize);
    let mut out = Vec::with_capacity(voxel_count * 4);
    for (cb, nb) in cloud_r32
        .bytes
        .chunks_exact(4)
        .zip(noise_r32.bytes.chunks_exact(4))
        .take(voxel_count)
    {
        let cv = f32::from_le_bytes([cb[0], cb[1], cb[2], cb[3]]).clamp(0.0, 1.0);
        let nv = f32::from_le_bytes([nb[0], nb[1], nb[2], nb[3]]).clamp(0.0, 1.0);
        out.push((cv * 255.0).round() as u8);
        out.push((nv * 255.0).round() as u8);
        out.push(255);
        out.push(255);
    }
    Ok(CpuTexture3dData {
        name: "packed_cloud_noise_3d".to_owned(),
        width: cloud_r32.width,
        height: cloud_r32.height,
        depth: cloud_r32.depth,
        format: TextureFormat::Rgba8Unorm,
        bytes: out,
    })
}
