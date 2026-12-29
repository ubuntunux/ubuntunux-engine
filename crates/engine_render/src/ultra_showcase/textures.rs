//! Deterministic procedural `256×256` RGBA8 PBR textures for the Way-A Ultra Showcase.

use crate::rhi::{CpuTextureData, TextureFormat};

const TEX_SZ: u32 = 256;

fn hash2(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = (x as u32)
        .wrapping_mul(374_761_393)
        .wrapping_add((y as u32).wrapping_mul(668_265_263))
        .wrapping_add(seed.wrapping_mul(1_274_126_177));
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    ((h ^ (h >> 16)) & 0x00FF_FFFF) as f32 / 16_777_215.0
}

fn value_noise(x: f32, y: f32, period: i32, seed: u32) -> f32 {
    let xi = x.floor() as i32;
    let yi = y.floor() as i32;
    let xf = x - xi as f32;
    let yf = y - yi as f32;
    let u = xf * xf * (3.0 - 2.0 * xf);
    let v = yf * yf * (3.0 - 2.0 * yf);
    let x0 = xi.rem_euclid(period);
    let x1 = (xi + 1).rem_euclid(period);
    let y0 = yi.rem_euclid(period);
    let y1 = (yi + 1).rem_euclid(period);
    let a = hash2(x0, y0, seed);
    let b = hash2(x1, y0, seed);
    let c = hash2(x0, y1, seed);
    let d = hash2(x1, y1, seed);
    let ab = a + (b - a) * u;
    let cd = c + (d - c) * u;
    ab + (cd - ab) * v
}

fn fbm_tile(u: f32, v: f32, base_freq: i32, octaves: u32, seed: u32) -> f32 {
    let mut sum = 0.0;
    let mut amp = 0.5;
    let mut norm = 0.0;
    let mut freq = base_freq;
    for o in 0..octaves {
        sum += amp * value_noise(u * freq as f32, v * freq as f32, freq, seed + o * 19);
        norm += amp;
        amp *= 0.5;
        freq *= 2;
    }
    sum / norm.max(1e-4)
}

fn to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn make_tex(name: &str, srgb: bool, f: impl Fn(f32, f32) -> [u8; 4]) -> CpuTextureData {
    let mut rgba = Vec::with_capacity((TEX_SZ * TEX_SZ * 4) as usize);
    for y in 0..TEX_SZ {
        let v = (y as f32 + 0.5) / TEX_SZ as f32;
        for x in 0..TEX_SZ {
            let u = (x as f32 + 0.5) / TEX_SZ as f32;
            rgba.extend_from_slice(&f(u, v));
        }
    }
    let size = rgba.len();
    CpuTextureData {
        name: name.to_owned(),
        width: TEX_SZ,
        height: TEX_SZ,
        format: if srgb {
            TextureFormat::Rgba8Srgb
        } else {
            TextureFormat::Rgba8Unorm
        },
        mips: vec![crate::rhi::MipSlice {
            level: 0,
            width: TEX_SZ,
            height: TEX_SZ,
            offset: 0,
            size,
        }],
        bytes: rgba,
    }
}

pub struct ShowcaseTextureSet {
    pub sand: CpuTextureData,
    pub grass: CpuTextureData,
    pub soil: CpuTextureData,
    pub basalt_cliff: CpuTextureData,
    pub alpine_ridge: CpuTextureData,
    pub ashlar_stone: CpuTextureData,
    pub wood_bark: CpuTextureData,
    pub armor_metal: CpuTextureData,
    pub leaf_cutout: CpuTextureData,
    pub skin_base: CpuTextureData,
    pub face_eyes: CpuTextureData,
    pub face_mouth: CpuTextureData,
    pub rune_decal: CpuTextureData,
}

impl ShowcaseTextureSet {
    pub fn generate() -> Self {
        let sand = make_tex("ultra_sand", true, |u, v| {
            let ripple = (v * 38.0 + fbm_tile(u, v, 4, 3, 11) * 3.5).sin() * 0.5 + 0.5;
            let grit = fbm_tile(u, v, 16, 3, 17);
            let k = 0.72 + 0.18 * ripple + 0.16 * grit;
            [to_u8(0.76 * k), to_u8(0.67 * k), to_u8(0.49 * k), 255]
        });

        let grass = make_tex("ultra_grass", true, |u, v| {
            let n = fbm_tile(u, v, 6, 4, 23);
            let blade = fbm_tile(u, v, 24, 2, 31);
            let r = 0.16 + 0.12 * n + 0.06 * blade;
            let g = 0.34 + 0.22 * n + 0.10 * blade;
            let b = 0.10 + 0.06 * n;
            [to_u8(r), to_u8(g), to_u8(b), 255]
        });

        let soil = make_tex("ultra_soil", true, |u, v| {
            let n = fbm_tile(u, v, 8, 4, 41);
            let pebble = fbm_tile(u, v, 20, 2, 47);
            let k = 0.65 + 0.35 * n + 0.14 * pebble;
            [to_u8(0.36 * k), to_u8(0.28 * k), to_u8(0.20 * k), 255]
        });

        let basalt_cliff = make_tex("ultra_basalt_cliff", true, |u, v| {
            let strata = (v * 20.0 + fbm_tile(u, v, 4, 4, 53) * 4.2).sin() * 0.5 + 0.5;
            let crack = fbm_tile(u, v, 12, 4, 61);
            let lum = 0.18 + 0.18 * strata + 0.14 * crack;
            [to_u8(lum * 0.96), to_u8(lum * 1.0), to_u8(lum * 1.08), 255]
        });

        let alpine_ridge = make_tex("ultra_alpine_ridge", true, |u, v| {
            let n = fbm_tile(u, v, 8, 4, 71);
            let lum = 0.52 + 0.34 * n;
            [to_u8(lum * 0.97), to_u8(lum * 0.99), to_u8(lum * 1.03), 255]
        });

        let ashlar_stone = make_tex("ultra_ashlar_stone", true, |u, v| {
            let row = (v * 6.0).floor();
            let rx = (u * 3.0 + if (row as i32) % 2 == 0 { 0.0 } else { 0.5 }).fract();
            let ry = (v * 6.0).fract();
            let mortar = !(0.045..=0.955).contains(&rx) || !(0.07..=0.93).contains(&ry);
            let n = fbm_tile(u, v, 8, 4, 83);
            let block_var = hash2(rx as i32 + (u * 3.0) as i32, row as i32, 89) * 0.16;
            if mortar {
                let m = 0.24 + 0.08 * n;
                [to_u8(m), to_u8(m * 0.98), to_u8(m * 0.92), 255]
            } else {
                let k = 0.50 + 0.20 * n + block_var;
                [to_u8(k * 1.02), to_u8(k * 0.96), to_u8(k * 0.86), 255]
            }
        });

        let wood_bark = make_tex("ultra_wood_bark", true, |u, v| {
            let furrow = (u * 26.0 + fbm_tile(u, v, 6, 3, 97) * 2.5).sin() * 0.5 + 0.5;
            let n = fbm_tile(u, v, 10, 3, 101);
            let k = 0.45 + 0.35 * furrow + 0.25 * n;
            [to_u8(0.32 * k), to_u8(0.22 * k), to_u8(0.14 * k), 255]
        });

        let armor_metal = make_tex("ultra_armor_metal", true, |u, v| {
            let brush = fbm_tile(u * 0.4, v * 3.0, 12, 3, 113);
            let trim = (v * 12.0).fract() < 0.14 || (v * 12.0).fract() > 0.88;
            if trim {
                let k = 0.78 + 0.22 * brush;
                [to_u8(0.95 * k), to_u8(0.76 * k), to_u8(0.34 * k), 255]
            } else {
                let k = 0.52 + 0.28 * brush;
                [to_u8(0.66 * k), to_u8(0.72 * k), to_u8(0.82 * k), 255]
            }
        });

        let leaf_cutout = make_tex("ultra_leaf_cutout", true, |u, v| {
            let mut inside = false;
            let mut shade = 0.0_f32;
            let centers = [
                (0.50, 0.50, 0.24, 0.34),
                (0.28, 0.44, 0.20, 0.26),
                (0.72, 0.44, 0.20, 0.26),
                (0.38, 0.72, 0.18, 0.22),
                (0.64, 0.70, 0.18, 0.22),
                (0.50, 0.22, 0.17, 0.22),
            ];
            for (cx, cy, rx, ry) in centers {
                let dx = (u - cx) / rx;
                let dy = (v - cy) / ry;
                let d2 = dx * dx + dy * dy;
                let serrate = 0.08 * ((dx.atan2(dy)) * 7.0).sin();
                if d2 < 1.0 + serrate {
                    inside = true;
                    shade = shade.max(1.0 - d2 * 0.45);
                }
            }
            if !inside {
                return [32, 82, 24, 0];
            }
            let n = fbm_tile(u, v, 10, 3, 131);
            let vein = (1.0 - ((u - 0.5).abs() * 24.0).min(1.0)) * 0.18;
            let k = 0.62 + 0.38 * shade + 0.22 * n + vein;
            [to_u8(0.22 * k), to_u8(0.56 * k), to_u8(0.14 * k), 255]
        });

        let skin_base = make_tex("ultra_skin_base", true, |u, v| {
            let pore = fbm_tile(u, v, 20, 3, 149);
            let cheek = (-((u - 0.28).powi(2) + (v - 0.55).powi(2)) * 22.0).exp()
                + (-((u - 0.72).powi(2) + (v - 0.55).powi(2)) * 22.0).exp();
            let r = 0.86 + 0.08 * cheek + 0.04 * (pore - 0.5);
            let g = 0.68 - 0.03 * cheek + 0.04 * (pore - 0.5);
            let b = 0.56 - 0.05 * cheek + 0.03 * (pore - 0.5);
            [to_u8(r), to_u8(g), to_u8(b), 255]
        });

        let face_eyes = make_tex("ultra_face_eyes", true, |u, v| {
            let mut out = [0u8; 4];
            for ex in [0.34_f32, 0.66_f32] {
                let dx = (u - ex) / 0.09;
                let dy = (v - 0.60) / 0.05;
                let d2 = dx * dx + dy * dy;
                if d2 < 1.0 {
                    out = [242, 240, 236, 255];
                    let ix = (u - ex) / 0.038;
                    let iy = (v - 0.60) / 0.038;
                    let id2 = ix * ix + iy * iy;
                    if id2 < 1.0 {
                        out = [56, 138, 192, 255];
                        if id2 < 0.30 {
                            out = [18, 22, 28, 255];
                        } else if (u - (ex - 0.012)).hypot(v - 0.614) < 0.010 {
                            out = [255, 255, 255, 255];
                        }
                    }
                }
                // Eyebrow
                if (u - ex).abs() < 0.095 && (v - (0.69 - (u - ex).abs() * 0.25)).abs() < 0.016 {
                    out = [68, 48, 36, 255];
                }
            }
            out
        });

        let face_mouth = make_tex("ultra_face_mouth", true, |u, v| {
            let dx = (u - 0.50) / 0.14;
            let curve = 0.34 + 0.035 * dx * dx;
            let dy = (v - curve) / 0.032;
            if dx * dx + dy * dy < 1.0 {
                let mid = (v - curve).abs() < 0.008;
                if mid {
                    [110, 42, 46, 255]
                } else {
                    [198, 98, 94, 255]
                }
            } else {
                [0, 0, 0, 0]
            }
        });

        let rune_decal = make_tex("ultra_rune_decal", true, |u, v| {
            let dx = u - 0.5;
            let dy = v - 0.5;
            let r = dx.hypot(dy);
            let ang = dy.atan2(dx);
            let outer_ring = (r - 0.42).abs() < 0.025;
            let inner_ring = (r - 0.26).abs() < 0.018;
            let spokes = r > 0.26 && r < 0.42 && ((ang * 8.0).sin().abs() > 0.92);
            let star = r < 0.24 && (((ang * 3.0).cos()).abs() < 0.18);
            if outer_ring || inner_ring || spokes || star {
                [255, 206, 92, 235]
            } else {
                [255, 180, 64, 0]
            }
        });

        Self {
            sand,
            grass,
            soil,
            basalt_cliff,
            alpine_ridge,
            ashlar_stone,
            wood_bark,
            armor_metal,
            leaf_cutout,
            skin_base,
            face_eyes,
            face_mouth,
            rune_decal,
        }
    }
}
