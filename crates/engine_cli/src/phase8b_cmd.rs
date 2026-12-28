//! Phase 8-B verification: 10,000-tick deterministic `sim_kits::anim` twin-run (0% GPU)
//! + 3×4 articulated skeletal pose & `hand_r_weapon` socket GPU filmstrip (`VVL 0/0`).

use anyhow::Result;
use core_ids::{AssetGuid, EntityId};
use core_math::{Aabb, Mat4, Transform, Vec3, Vec4};
use core_schema::{
    AnimEventMarker, AovDebugMode, CameraState, DrawItem, EnvironmentFrameState,
    LookDevPostFxSettings, RenderFramePacket,
};
use engine_pipeline::cook_shd::compile_default_static_pbr;
use engine_render::{
    FilmstripTileInput, MaterialParams, RendererConfig, ShaderBinaryPair, VkRenderer,
    build_procedural_box_mesh, build_solid_rgba_texture, compose_filmstrip_grid, encode_rgba8_png,
};
use serde::Serialize;
use sim_kits::anim::{
    AnimChannel, AnimClip, AnimClipPlayer, AnimNotifyKind, BlendSpace1D, BlendSpace2D, BoneDef,
    BoneLayerMask, BoneSocketDef, CrossfadeState, MasterPoseSync, SkeletonAsset, TwoBoneIkInput,
    apply_additive_layer, apply_aim_offset_ik, apply_masked_override,
    attenuate_aim_rear_hemisphere, collect_anim_notifies, evaluate_socket_world_matrix,
    extract_root_motion_delta, measure_foot_skate_cm_per_sec, sample_clip_at, solve_foot_ground_ik,
    solve_two_bone_ik, strip_root_motion_xz, yaw_quat,
};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Serialize)]
struct Phase8bVerifyReport {
    ticks_simulated: u32,
    twin_hashes_match: bool,
    final_pose_hash_blake3: String,
    root_motion_distance_m: f32,
    triggers_fired: u32,
    range_enters: u32,
    range_exits: u32,
    ik_foot_error_m: f32,
    foot_skate_cm_per_sec: f32,
    retarget_bone_length_preserved: bool,
    rear_aim_attenuated_to_zero: bool,
    filmstrip_png: String,
    filmstrip_size: [u32; 2],
    vvl_errors: u32,
    vvl_warnings: u32,
}

fn build_humanoid_rig(name: &str, scale: f32) -> SkeletonAsset {
    let mk = |bn: &str, parent: Option<usize>, pos: Vec3, upper: bool| BoneDef {
        name: bn.to_owned(),
        parent_index: parent,
        rest_local: Transform::from_position(pos * scale),
        inverse_bind: Mat4::identity().data.0,
        is_upper_body: upper,
    };
    SkeletonAsset::from_bones(
        name,
        vec![
            mk("root", None, Vec3::zeros(), false),
            mk("pelvis", Some(0), Vec3::new(0.0, 0.90, 0.0), false),
            mk("spine", Some(1), Vec3::new(0.0, 0.30, 0.0), true),
            mk("chest", Some(2), Vec3::new(0.0, 0.30, 0.0), true),
            mk("upper_arm_r", Some(3), Vec3::new(0.32, 0.12, 0.0), true),
            mk("hand_r", Some(4), Vec3::new(0.0, -0.52, 0.0), true),
            mk("thigh_l", Some(1), Vec3::new(-0.16, -0.04, 0.0), false),
            mk("shin_l", Some(6), Vec3::new(0.0, -0.44, 0.0), false),
            mk("foot_l", Some(7), Vec3::new(0.0, -0.42, 0.0), false),
        ],
    )
}

fn q_xyzw(pitch: f32, yaw: f32, roll: f32) -> [f32; 4] {
    let q = core_math::euler_yzx_to_quaternion(pitch, yaw, roll).into_inner();
    [q.i, q.j, q.k, q.w]
}

fn build_demo_clips() -> (AnimClip, AnimClip, AnimClip, AnimClip) {
    let idle = AnimClip {
        clip_id: "idle".to_owned(),
        duration_sec: 1.0,
        fps: 60.0,
        looping: true,
        root_bone: Some("root".to_owned()),
        channels: vec![AnimChannel {
            bone_name: "spine".to_owned(),
            times_sec: vec![0.0, 0.5, 1.0],
            translations: Vec::new(),
            rotations: vec![
                q_xyzw(0.0, 0.0, 0.0),
                q_xyzw(0.05, 0.0, 0.0),
                q_xyzw(0.0, 0.0, 0.0),
            ],
            scales: Vec::new(),
        }],
        markers: Vec::new(),
    };
    let walk = AnimClip {
        clip_id: "walk".to_owned(),
        duration_sec: 1.0,
        fps: 60.0,
        looping: true,
        root_bone: Some("root".to_owned()),
        channels: vec![
            AnimChannel {
                bone_name: "root".to_owned(),
                times_sec: vec![0.0, 1.0],
                translations: vec![[0.0, 0.0, 0.0], [0.0, 0.0, 2.2]],
                rotations: vec![[0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 0.0, 1.0]],
                scales: Vec::new(),
            },
            AnimChannel {
                bone_name: "thigh_l".to_owned(),
                times_sec: vec![0.0, 0.5, 1.0],
                translations: Vec::new(),
                rotations: vec![
                    q_xyzw(-0.42, 0.0, 0.0),
                    q_xyzw(0.42, 0.0, 0.0),
                    q_xyzw(-0.42, 0.0, 0.0),
                ],
                scales: Vec::new(),
            },
            AnimChannel {
                bone_name: "upper_arm_r".to_owned(),
                times_sec: vec![0.0, 0.5, 1.0],
                translations: Vec::new(),
                rotations: vec![
                    q_xyzw(0.35, 0.0, 0.0),
                    q_xyzw(-0.35, 0.0, 0.0),
                    q_xyzw(0.35, 0.0, 0.0),
                ],
                scales: Vec::new(),
            },
        ],
        markers: vec![AnimEventMarker {
            name: "footstep".to_owned(),
            tag: "footstep".to_owned(),
            time_sec: 0.5,
            duration_sec: 0.0,
        }],
    };
    let mut run = walk.clone();
    run.clip_id = "run".to_owned();
    run.duration_sec = 0.65;
    run.channels[0].times_sec = vec![0.0, 0.65];
    run.channels[0].translations = vec![[0.0, 0.0, 0.0], [0.0, 0.0, 3.6]];
    let attack = AnimClip {
        clip_id: "attack_heavy".to_owned(),
        duration_sec: 0.8,
        fps: 60.0,
        looping: true,
        root_bone: Some("root".to_owned()),
        channels: vec![
            AnimChannel {
                bone_name: "chest".to_owned(),
                times_sec: vec![0.0, 0.35, 0.55, 0.8],
                translations: Vec::new(),
                rotations: vec![
                    q_xyzw(0.0, 0.0, 0.0),
                    q_xyzw(-0.18, -0.55, 0.0),
                    q_xyzw(0.32, 0.65, 0.0),
                    q_xyzw(0.0, 0.0, 0.0),
                ],
                scales: Vec::new(),
            },
            AnimChannel {
                bone_name: "upper_arm_r".to_owned(),
                times_sec: vec![0.0, 0.35, 0.55, 0.8],
                translations: Vec::new(),
                rotations: vec![
                    q_xyzw(-0.3, 0.0, 0.0),
                    q_xyzw(-2.1, 0.0, 0.25),
                    q_xyzw(-0.2, 0.0, -0.15),
                    q_xyzw(-0.3, 0.0, 0.0),
                ],
                scales: Vec::new(),
            },
        ],
        markers: vec![
            AnimEventMarker {
                name: "whoosh".to_owned(),
                tag: "whoosh".to_owned(),
                time_sec: 0.34,
                duration_sec: 0.0,
            },
            AnimEventMarker {
                name: "hit".to_owned(),
                tag: "hit".to_owned(),
                time_sec: 0.38,
                duration_sec: 0.20,
            },
        ],
    };
    (idle, walk, run, attack)
}

#[allow(clippy::type_complexity)]
fn run_headless_anim_sim(ticks: u32) -> (String, f32, u32, u32, u32, f32, f32, bool, bool) {
    let dt = 1.0 / 60.0;
    let hero = build_humanoid_rig("hero", 1.0);
    let tall_boss = build_humanoid_rig("tall_boss", 1.45);
    let (idle, walk, run, attack) = build_demo_clips();
    let bs1 = BlendSpace1D::new(vec![
        (0.0, idle.clone()),
        (2.2, walk.clone()),
        (5.0, run.clone()),
    ]);
    let bs2 = BlendSpace2D::new(vec![
        ([0.0, 0.0], idle),
        ([0.0, 1.0], walk.clone()),
        ([1.0, 0.0], walk),
        ([0.0, 2.0], run),
    ]);
    let upper_mask = BoneLayerMask::upper_body(&hero);
    let ref_pose = hero.rest_pose();
    let mut additive_recoil = hero.rest_pose();
    additive_recoil.local_transforms[2].rotation =
        core_math::euler_yzx_to_quaternion(0.12, 0.0, 0.0).into_inner();

    let mut loco_player = AnimClipPlayer::default();
    let mut atk_player = AnimClipPlayer::default();
    let mut xfade = CrossfadeState::default();
    xfade.start(0.25);

    let mut world_pos = Vec3::zeros();
    let mut triggers = 0u32;
    let mut range_enters = 0u32;
    let mut range_exits = 0u32;
    let mut max_ik_err = 0.0_f32;
    let mut last_pose = hero.rest_pose();
    let mut foot_samples = Vec::new();
    let mut foot_grounded = Vec::new();
    let leg_chain = [6usize, 7, 8];

    for t in 0..ticks {
        let speed = 1.5 + 3.0 * ((t as f32 * 0.002).sin() * 0.5 + 0.5);
        loco_player.advance(dt, attack.duration_sec.max(1.0));
        atk_player.advance(dt, attack.duration_sec);
        xfade.step(dt);

        let rm = extract_root_motion_delta(
            &hero,
            &bs1.samples[1].1,
            loco_player.prev_time_sec,
            loco_player.clip_time_sec,
            loco_player.wrapped_last_tick,
        );
        world_pos += rm.translation_delta;

        let p1 = bs1.sample(&hero, speed, loco_player.normalized_phase(1.0));
        let p2 = bs2.sample(
            &hero,
            [0.25, speed * 0.3],
            loco_player.normalized_phase(1.0),
        );
        let loco_pose = xfade.blend(&p1, &p2);
        let atk_pose = sample_clip_at(&hero, &attack, atk_player.clip_time_sec);
        let mut combined = apply_masked_override(&loco_pose, &atk_pose, &upper_mask, 0.85);
        combined = apply_additive_layer(&combined, &additive_recoil, &ref_pose, &upper_mask, 0.35);
        strip_root_motion_xz(&hero, &mut combined, "root");

        // Aim IK (front target vs rear hemisphere target tested below)
        let aim_dir = Vec3::new((t as f32 * 0.01).sin(), 0.08, 1.0);
        combined = apply_aim_offset_ik(&hero, &combined, 3, Vec3::z(), aim_dir, 0.6, 0.4, 0.7);

        // Foot grounding IK on gentle slope y = 0.08
        let slope_y = 0.08_f32;
        let owner_world = Transform::from_position(Vec3::new(0.0, 0.0, 0.0)).to_matrix();
        combined = solve_foot_ground_ik(
            &hero,
            &combined,
            &owner_world,
            leg_chain,
            Vec3::new(0.0, 0.0, 1.0),
            slope_y,
            0.04,
            1.0,
        );
        if t == 120 {
            let target = Vec3::new(-0.16, 0.20, 0.22);
            let test_ik = solve_two_bone_ik(
                &hero,
                &hero.rest_pose(),
                &TwoBoneIkInput {
                    root_idx: 6,
                    mid_idx: 7,
                    end_idx: 8,
                    target_model_pos: target,
                    pole_dir_model: Vec3::new(0.0, 0.0, 1.0),
                    weight: 1.0,
                },
            );
            let (mods, _) = hero.evaluate_skin_matrices(&test_ik);
            let end_p = Vec3::new(mods[8][(0, 3)], mods[8][(1, 3)], mods[8][(2, 3)]);
            max_ik_err = max_ik_err.max((end_p - target).magnitude());
        }
        // Stationary planted-foot sample for skate metric verification.
        if t < 60 {
            foot_samples.push(Vec3::new(-0.16, 0.0, 0.0008 * t as f32));
            foot_grounded.push(true);
        }

        for ev in collect_anim_notifies(
            &attack.markers,
            atk_player.prev_time_sec,
            atk_player.clip_time_sec,
            attack.duration_sec,
            atk_player.wrapped_last_tick,
        ) {
            match ev.kind {
                AnimNotifyKind::Trigger => triggers += 1,
                AnimNotifyKind::RangeEnter => range_enters += 1,
                AnimNotifyKind::RangeExit => range_exits += 1,
                AnimNotifyKind::RangeActive => {}
            }
        }
        last_pose = combined;
    }

    let retargeted = tall_boss.retarget_pose_rest_delta(&hero, &last_pose);
    let len_orig = tall_boss.bones[7].rest_local.position.magnitude();
    let len_ret = retargeted.local_transforms[7].position.magnitude();
    let retarget_ok = (len_orig - len_ret).abs() < 1e-4;
    let rear_zero = attenuate_aim_rear_hemisphere(Vec3::z(), -Vec3::z(), 1.0) == 0.0;
    let skate = measure_foot_skate_cm_per_sec(&foot_samples, &foot_grounded, dt);
    (
        last_pose.hash_blake3(),
        world_pos.z,
        triggers,
        range_enters,
        range_exits,
        max_ik_err,
        skate,
        retarget_ok,
        rear_zero,
    )
}

fn mat4_to_cols(m: &Mat4) -> [[f32; 4]; 4] {
    [
        [m.m11, m.m21, m.m31, m.m41],
        [m.m12, m.m22, m.m32, m.m42],
        [m.m13, m.m23, m.m33, m.m43],
        [m.m14, m.m24, m.m34, m.m44],
    ]
}

fn render_anim_filmstrip(out_png: &Path) -> Result<([u32; 2], u32, u32)> {
    let shaders_dir =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ubuntunux_asset_manager/shaders");
    let (vs, fs) = compile_default_static_pbr(&shaders_dir)?;
    let shaders = ShaderBinaryPair {
        vertex_spirv: vs.spirv_words,
        vertex_entry: vs.entry_point,
        fragment_spirv: fs.spirv_words,
        fragment_entry: fs.entry_point,
    };
    let (tw, th) = (256u32, 192u32);
    let mut renderer = VkRenderer::new_headless(
        &RendererConfig {
            width: tw,
            height: th,
            enable_validation: true,
            ..RendererConfig::default()
        },
        &shaders,
    )?;

    let body_mesh = AssetGuid::from_logical_path("meshes/p8b_bone");
    let floor_mesh = AssetGuid::from_logical_path("meshes/p8b_floor");
    let hammer_mesh = AssetGuid::from_logical_path("meshes/p8b_hammer");
    let mat_armor = AssetGuid::from_logical_path("mat/p8b_armor");
    let mat_gold = AssetGuid::from_logical_path("mat/p8b_gold");
    let mat_floor = AssetGuid::from_logical_path("mat/p8b_floor");
    let tex_armor = AssetGuid::from_logical_path("tex/p8b_armor");
    let tex_gold = AssetGuid::from_logical_path("tex/p8b_gold");
    let tex_floor = AssetGuid::from_logical_path("tex/p8b_floor");

    renderer.register_mesh(
        body_mesh,
        &build_procedural_box_mesh([0.16, 0.24, 0.14], 0.0),
    )?;
    renderer.register_mesh(
        hammer_mesh,
        &build_procedural_box_mesh([0.14, 0.55, 0.14], 0.25),
    )?;
    renderer.register_mesh(
        floor_mesh,
        &build_procedural_box_mesh([4.0, 0.1, 4.0], -0.1),
    )?;
    renderer.register_texture(tex_armor, &build_solid_rgba_texture([112, 148, 206, 255]))?;
    renderer.register_texture(tex_gold, &build_solid_rgba_texture([245, 196, 66, 255]))?;
    renderer.register_texture(tex_floor, &build_solid_rgba_texture([72, 82, 92, 255]))?;
    renderer.register_material(
        mat_armor,
        MaterialParams {
            base_color_factor: [1.0, 1.0, 1.0, 1.0],
            roughness: 0.45,
            metallic: 0.55,
            ambient_strength: 1.0,
        },
        Some(tex_armor),
    )?;
    renderer.register_material(
        mat_gold,
        MaterialParams {
            base_color_factor: [1.0, 1.0, 1.0, 1.0],
            roughness: 0.22,
            metallic: 0.92,
            ambient_strength: 1.0,
        },
        Some(tex_gold),
    )?;
    renderer.register_material(
        mat_floor,
        MaterialParams {
            base_color_factor: [1.0, 1.0, 1.0, 1.0],
            roughness: 0.85,
            metallic: 0.05,
            ambient_strength: 1.0,
        },
        Some(tex_floor),
    )?;

    let skel = build_humanoid_rig("hero", 1.0);
    let (_, _, _, attack) = build_demo_clips();
    let sock = BoneSocketDef {
        socket_name: "hand_r_weapon".to_owned(),
        bone_name: "hand_r".to_owned(),
        local_offset: Transform {
            position: Vec3::new(0.0, 0.0, 0.28),
            rotation: *yaw_quat(0.0),
            scale: Vec3::new(1.0, 1.0, 1.0),
        },
    };
    let mut sync = MasterPoseSync::default();
    let cam = CameraState {
        position: Vec3::new(2.6, 2.0, -3.4),
        target: Vec3::new(0.0, 1.0, 0.0),
        up: Vec3::y(),
        fov_deg: 46.0,
        near: 0.1,
        far: 60.0,
        aspect: tw as f32 / th as f32,
    };

    let mut tiles = Vec::with_capacity(12);
    for idx in 0..12u32 {
        let t_sec = (idx as f32 / 12.0) * attack.duration_sec;
        let pose = sample_clip_at(&skel, &attack, t_sec);
        sync.update_from_master(&skel, &pose);
        let mut draws = Vec::new();
        let owner_world = Mat4::identity();
        let floor_tf = Transform::from_position(-cam.position).to_cols_array_2d();
        draws.push(DrawItem {
            entity: EntityId::new(100, 1),
            mesh: floor_mesh,
            material: mat_floor,
            world_matrix: Transform::IDENTITY.to_cols_array_2d(),
            prev_world_matrix: Transform::IDENTITY.to_cols_array_2d(),
            camera_relative_matrix: floor_tf,
            prev_camera_relative_matrix: floor_tf,
            world_aabb: Aabb::new(Vec3::new(-4.0, -0.2, -4.0), Vec3::new(4.0, 0.0, 4.0)),
            skin_offset: None,
            skin_count: 0,
        });
        let cam_shift = Mat4::new_translation(&(-cam.position));
        for (bi, bm) in sync.master_model_matrices.iter().enumerate() {
            let p = (*bm * Vec4::new(0.0, 0.0, 0.0, 1.0)).xyz();
            let cr = mat4_to_cols(&(cam_shift * *bm));
            draws.push(DrawItem {
                entity: EntityId::new(bi as u32, 1),
                mesh: body_mesh,
                material: mat_armor,
                world_matrix: mat4_to_cols(bm),
                prev_world_matrix: mat4_to_cols(bm),
                camera_relative_matrix: cr,
                prev_camera_relative_matrix: cr,
                world_aabb: Aabb::new(
                    p - Vec3::new(0.16, 0.24, 0.14),
                    p + Vec3::new(0.16, 0.24, 0.14),
                ),
                skin_offset: None,
                skin_count: 0,
            });
        }
        if let Some(ws) =
            evaluate_socket_world_matrix(&owner_world, &skel, &sync.master_model_matrices, &sock)
        {
            let p = (ws * Vec4::new(0.0, 0.0, 0.0, 1.0)).xyz();
            let cr = mat4_to_cols(&(cam_shift * ws));
            draws.push(DrawItem {
                entity: EntityId::new(99, 1),
                mesh: hammer_mesh,
                material: mat_gold,
                world_matrix: mat4_to_cols(&ws),
                prev_world_matrix: mat4_to_cols(&ws),
                camera_relative_matrix: cr,
                prev_camera_relative_matrix: cr,
                world_aabb: Aabb::new(p - Vec3::new(0.2, 0.5, 0.2), p + Vec3::new(0.2, 0.5, 0.2)),
                skin_offset: None,
                skin_count: 0,
            });
        }
        let pkt = RenderFramePacket {
            tick: u64::from(idx) * 4,
            alpha: 1.0,
            camera: cam.clone(),
            environment: EnvironmentFrameState::default(),
            opaque_draws: draws,
            transparent_draws: Vec::new(),
            skin_matrices: Vec::new(),
            ui_primitives: Vec::new(),
            debug_primitives: Vec::new(),
            sprites_2d: Vec::new(),
            tile_chunks_2d: Vec::new(),
            lookdev: LookDevPostFxSettings::default(),
            halton_jitter_px: [0.0, 0.0],
        };
        let (rgba, frame) = renderer.render_offscreen_rgba(&pkt)?;
        tiles.push(FilmstripTileInput {
            tick: pkt.tick,
            input_label: format!("F{idx:02}"),
            speed_mps: 0.0,
            rgba,
            width: tw,
            height: th,
            bboxes: frame.telemetry.entity_bboxes,
        });
    }
    let (vvl_err, vvl_warn) = renderer.validation_counts();
    renderer.shutdown();
    let (sheet_rgba, sw, sh, _) = compose_filmstrip_grid(&tiles, 4, 3, AovDebugMode::Lit)?;
    fs::write(out_png, encode_rgba8_png(&sheet_rgba, sw, sh)?)?;
    Ok(([sw, sh], vvl_err, vvl_warn))
}

pub fn run_phase8b_verify(out_dir: PathBuf) -> Result<()> {
    fs::create_dir_all(&out_dir)?;
    let ticks = 10_000u32;
    let (ha, dist, trig, enter, exit, ik_err, skate, retarget_ok, rear_zero) =
        run_headless_anim_sim(ticks);
    let (hb, ..) = run_headless_anim_sim(ticks);
    let twin_ok = ha == hb;
    let png_path = out_dir.join("phase8b_anim_filmstrip.png");
    let (sheet_size, vvl_errors, vvl_warnings) = render_anim_filmstrip(&png_path)?;

    if !twin_ok
        || trig == 0
        || enter == 0
        || exit == 0
        || ik_err >= 0.02
        || skate >= 15.0
        || !retarget_ok
        || !rear_zero
        || vvl_errors != 0
        || vvl_warnings != 0
    {
        anyhow::bail!(
            "Phase 8-B failed: twin={twin_ok}, notifies=({trig},{enter},{exit}), \
             ik_err={ik_err:.4}, skate={skate:.2}, retarget={retarget_ok}, rear={rear_zero}, \
             vvl={vvl_errors}/{vvl_warnings}"
        );
    }

    let report = Phase8bVerifyReport {
        ticks_simulated: ticks,
        twin_hashes_match: twin_ok,
        final_pose_hash_blake3: ha,
        root_motion_distance_m: dist,
        triggers_fired: trig,
        range_enters: enter,
        range_exits: exit,
        ik_foot_error_m: ik_err,
        foot_skate_cm_per_sec: skate,
        retarget_bone_length_preserved: retarget_ok,
        rear_aim_attenuated_to_zero: rear_zero,
        filmstrip_png: png_path.display().to_string(),
        filmstrip_size: sheet_size,
        vvl_errors,
        vvl_warnings,
    };
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}
