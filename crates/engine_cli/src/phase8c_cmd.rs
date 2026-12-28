//! Phase 8-C verification: Binned SAH `CollisionBvh`, `KinematicCharacterMotor` obstacle course,
//! 3D weapon-socket swept `hit_query`, joint-limited `rapier3d` ragdoll, and `DebugWire` overlay PNG.

use anyhow::Result;
use core_ids::EntityId;
use core_math::{Aabb, Mat4, Transform, Vec3};
use core_schema::DebugPrimitive;
use engine_pipeline::cook_shd::{compile_phase7b_core_binaries, compile_phase7f_core_binaries};
use engine_render::{
    GlobalFrameUniform, InstanceDataGpu, MaterialDataGpu, NativeOverlayPass, Phase7fShaderBlobs,
    SHADING_DEFAULT_LIT, ShaderBinaryPair, build_debug_wire_vertices, build_procedural_box_mesh,
    build_solid_rgba_texture,
};
use serde::Serialize;
use sim_kits::anim::{BoneDef, SkeletonAsset, evaluate_socket_world_matrix, yaw_quat};
use sim_kits::hit_query::{HitFilterSet, sweep_weapon_capsule, weapon_capsule_from_socket_matrix};
use sim_kits::motor_kinematic::{
    KinematicCharacterMotor, KinematicMotorConfig, KinematicMotorInput, separate_actor_capsules,
};
use sim_kits::physics::{BoneCapsuleHitbox, PhysicsWorld, RagdollProfile};
use sim_kits::spatial::HeightField;
use sim_kits::spatial_bvh::{CollisionBvh, LAYER_DEFAULT};
use sim_world::BehaviorRegistry;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Serialize)]
struct Phase8cVerifyReport {
    sah_volumes: usize,
    sah_nodes: usize,
    sah_nodes_visited: usize,
    linear_nodes_visited: usize,
    sah_matches_bruteforce: bool,
    motor_ticks: u32,
    motor_twin_hashes_match: bool,
    floor_falls: u32,
    wall_tunnelings: u32,
    stepped_up_count: u32,
    wall_slide_count: u32,
    slope_rejected_count: u32,
    actor_separations: usize,
    sweep_hits_registered: usize,
    perturbed_tick_diverged: bool,
    ragdoll_bones: usize,
    ragdoll_min_y: f32,
    ragdoll_max_span_m: f32,
    overlay_png: String,
    vvl_errors: u32,
    vvl_warnings: u32,
}

fn mat4_to_cols(m: &Mat4) -> [[f32; 4]; 4] {
    [
        [m.m11, m.m21, m.m31, m.m41],
        [m.m12, m.m22, m.m32, m.m42],
        [m.m13, m.m23, m.m33, m.m43],
        [m.m14, m.m24, m.m34, m.m44],
    ]
}

fn build_course() -> (HeightField, CollisionBvh, Vec<Aabb>) {
    // Heightfield with a gentle 20 deg ramp on X < -2 and a steep 65 deg cliff on X > 4.
    let hf = HeightField::from_fn(
        33,
        33,
        0.5,
        |x, _z| {
            if x > 4.0 {
                (x - 4.0) * 2.2
            } else if x < -2.0 {
                (-2.0 - x) * 0.36
            } else {
                0.0
            }
        },
        |_x, _z| false,
    );
    let mut bvh = CollisionBvh::new();
    let mut boxes = Vec::new();
    for i in 0..4u32 {
        let top = (i + 1) as f32 * 0.30;
        let z0 = 0.8 + i as f32 * 0.9;
        let b = Aabb::new(Vec3::new(-1.5, 0.0, z0), Vec3::new(1.5, top, z0 + 0.95));
        bvh.insert(EntityId::new(10 + i, 1), b, LAYER_DEFAULT);
        boxes.push(b);
    }
    let wall = Aabb::new(Vec3::new(-12.0, 0.0, 4.6), Vec3::new(12.0, 3.0, 5.2));
    bvh.insert(EntityId::new(20, 1), wall, LAYER_DEFAULT);
    boxes.push(wall);
    bvh.rebuild_sah();
    (hf, bvh, boxes)
}

fn run_motor_course(
    hf: &HeightField,
    bvh: &CollisionBvh,
) -> (String, Vec<Vec3>, u32, u32, u32, u32, u32, usize) {
    let reg = BehaviorRegistry::default();
    let mut m =
        KinematicCharacterMotor::new(Vec3::new(0.0, 0.0, -0.5), KinematicMotorConfig::default());
    m.grounded = true;
    let mut path = Vec::new();
    let (mut falls, mut tunnels, mut steps, mut slides, mut slopes) =
        (0u32, 0u32, 0u32, 0u32, 0u32);
    let mut hasher = blake3::Hasher::new();
    for t in 0..360u32 {
        if t == 160 {
            m.apply_impulse(Vec3::new(3.5, 0.0, 0.5));
        }
        let move_xz = if t < 240 {
            [0.2, 1.0]
        } else {
            [1.0, 0.0] // test steep 65° cliff rejection on +X
        };
        let rep = m.step(
            "hero",
            &reg,
            KinematicMotorInput {
                move_xz,
                jump_pressed: t == 180,
                root_motion_delta: Vec3::zeros(),
            },
            hf,
            bvh,
            1.0 / 60.0,
        );
        if m.position.y < -0.2 {
            falls += 1;
        }
        if m.position.z > 4.62 {
            tunnels += 1;
        }
        steps += u32::from(rep.stepped_up);
        slides += u32::from(rep.wall_slid);
        slopes += u32::from(rep.slope_rejected);
        if t % 6 == 0 {
            path.push(m.position);
        }
        for v in [m.position.x, m.position.y, m.position.z] {
            hasher.update(&v.to_le_bytes());
        }
    }
    let mut actors = [
        (EntityId::new(1, 1), m.position, 0.45),
        (
            EntityId::new(2, 1),
            m.position + Vec3::new(0.25, 0.0, 0.0),
            0.45,
        ),
    ];
    let seps = separate_actor_capsules(&mut actors);
    (
        hasher.finalize().to_hex().to_string(),
        path,
        falls,
        tunnels,
        steps,
        slides,
        slopes,
        seps,
    )
}

fn build_ragdoll_rig() -> SkeletonAsset {
    let mk = |n: &str, p: Option<usize>, pos: Vec3, upper: bool| BoneDef {
        name: n.to_owned(),
        parent_index: p,
        rest_local: Transform::from_position(pos),
        inverse_bind: Mat4::identity().data.0,
        is_upper_body: upper,
    };
    SkeletonAsset::from_bones(
        "ragdoll_rig",
        vec![
            mk("pelvis", None, Vec3::new(0.0, 1.0, 0.0), false),
            mk("chest", Some(0), Vec3::new(0.0, 0.42, 0.0), true),
            mk("head", Some(1), Vec3::new(0.0, 0.34, 0.0), true),
            mk("upper_arm_r", Some(1), Vec3::new(0.28, 0.08, 0.0), true),
            mk("thigh_l", Some(0), Vec3::new(-0.14, -0.06, 0.0), false),
            mk("hand_r", Some(3), Vec3::new(0.0, -0.45, 0.0), true),
        ],
    )
}

fn run_sweep_test(skel: &SkeletonAsset, perturb_enemy_z: f32) -> (usize, Vec<Vec3>, Vec3) {
    let sock = sim_kits::anim::BoneSocketDef {
        socket_name: "hand_r_weapon".to_owned(),
        bone_name: "hand_r".to_owned(),
        local_offset: Transform::from_position(Vec3::new(0.0, 0.0, 0.2)),
    };
    let attacker = EntityId::new(1, 1);
    let enemy = EntityId::new(2, 1);
    let hurtboxes = vec![BoneCapsuleHitbox {
        entity: enemy,
        bone_name: "chest".to_owned(),
        start: Vec3::new(0.0, 0.7, 1.2 + perturb_enemy_z),
        end: Vec3::new(0.0, 1.5, 1.2 + perturb_enemy_z),
        radius: 0.32,
    }];
    let mut filter = HitFilterSet::new();
    let mut prev_cap = None;
    let mut hits = 0usize;
    let mut arc = Vec::new();
    let mut hit_pt = Vec3::new(0.0, 1.1, 1.2);
    for t in 0..48u32 {
        let yaw = -1.2 + (t as f32 / 47.0) * 2.4;
        let owner = Transform {
            position: Vec3::zeros(),
            rotation: *yaw_quat(yaw),
            scale: Vec3::new(1.0, 1.0, 1.0),
        }
        .to_matrix();
        let (mods, _) = skel.evaluate_skin_matrices(&skel.rest_pose());
        let ws = evaluate_socket_world_matrix(&owner, skel, &mods, &sock).unwrap();
        let cap = weapon_capsule_from_socket_matrix(
            &ws,
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(0.0, 0.0, 1.1),
            0.16,
        );
        arc.push(cap.end);
        if let Some(p) = prev_cap {
            for h in sweep_weapon_capsule(&p, &cap, &hurtboxes, attacker, &mut filter, 6) {
                hits += 1;
                hit_pt = h.hit_point;
            }
        }
        prev_cap = Some(cap);
    }
    (hits, arc, hit_pt)
}

fn render_debug_overlay(
    out_png: &Path,
    course_boxes: &[Aabb],
    path: &[Vec3],
    arc: &[Vec3],
    hit_pt: Vec3,
    ragdoll_pts: &[Vec3],
) -> Result<(u32, u32)> {
    let shaders_root = [
        PathBuf::from("ubuntunux_asset_manager/shaders"),
        PathBuf::from("ubuntunux-engine/ubuntunux_asset_manager/shaders"),
    ]
    .into_iter()
    .find(|p| p.is_dir())
    .unwrap_or_else(|| {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../ubuntunux_asset_manager/shaders")
    });
    let b7b = compile_phase7b_core_binaries(&shaders_root)?;
    let b7f = compile_phase7f_core_binaries(&shaders_root)?;
    let gb = ShaderBinaryPair {
        vertex_spirv: b7b.standard_vs.spirv_words,
        vertex_entry: b7b.standard_vs.entry_point,
        fragment_spirv: b7b.standard_fs.spirv_words,
        fragment_entry: b7b.standard_fs.entry_point,
    };
    let sp = ShaderBinaryPair {
        vertex_spirv: b7f.sprite_2d_vs.spirv_words,
        vertex_entry: b7f.sprite_2d_vs.entry_point,
        fragment_spirv: b7f.sprite_2d_fs.spirv_words,
        fragment_entry: b7f.sprite_2d_fs.entry_point,
    };
    let dw = ShaderBinaryPair {
        vertex_spirv: b7f.debug_wire_vs.spirv_words,
        vertex_entry: b7f.debug_wire_vs.entry_point,
        fragment_spirv: b7f.debug_wire_fs.spirv_words,
        fragment_entry: b7f.debug_wire_fs.entry_point,
    };
    let (w, h) = (640u32, 360u32);
    let mut pass = NativeOverlayPass::new_headless(
        w,
        h,
        w,
        h,
        16,
        &Phase7fShaderBlobs {
            gbuffer_standard: &gb,
            sprite_2d: &sp,
            debug_wire: &dw,
        },
    )?;
    let floor_sl = pass.append_mesh(&build_procedural_box_mesh([8.0, 0.1, 8.0], -0.1))?;
    let tex_sl = pass.register_texture(&build_solid_rgba_texture([58, 68, 82, 255]))?;
    let cam_pos = Vec3::new(6.8, 4.6, -4.4);
    let view = core_math::look_at_lh(
        &Vec3::zeros(),
        &(Vec3::new(0.0, 0.8, 2.0) - cam_pos),
        &Vec3::y(),
    );
    let proj = core_math::perspective_lh_reverse_z_vk(w as f32 / h as f32, 50.0, 0.2, 80.0);
    let vp_cols = mat4_to_cols(&(proj * view));
    let frame = GlobalFrameUniform {
        view_proj_cam_rel: vp_cols,
        prev_view_proj_cam_rel: vp_cols,
        view_cam_rel: mat4_to_cols(&view),
        sun_dir_intensity: [-0.5, 0.6, 0.6, 1.2],
        camera_world_pos_time: [cam_pos.x, cam_pos.y, cam_pos.z, 0.0],
        jitter_curr_prev: [0.0; 4],
        wind_dir_strength: [0.0; 4],
        screen_size_inv: [w as f32, h as f32, 1.0 / w as f32, 1.0 / h as f32],
    };
    let tf = Transform::from_position(-cam_pos);
    let instances = vec![InstanceDataGpu {
        camera_relative_model: tf.to_cols_array_2d(),
        prev_camera_relative_model: tf.to_cols_array_2d(),
        bounds_center_radius: [-cam_pos.x, -cam_pos.y, -cam_pos.z, 15.0],
        mesh_material_skin: [0, 0, 0, 1.0_f32.to_bits()],
        draw_cmd_template: [
            floor_sl.index_count,
            floor_sl.first_index,
            floor_sl.vertex_offset as u32,
            0,
        ],
    }];
    let materials = vec![MaterialDataGpu {
        base_color_factor: [1.0, 1.0, 1.0, 1.0],
        pbr_shading: [0.85, 0.05, 1.0, SHADING_DEFAULT_LIT],
        textures_0: [tex_sl, 1, 2, 0],
        ..Default::default()
    }];
    let mut prims = Vec::new();
    for b in course_boxes {
        prims.push(DebugPrimitive::Aabb {
            aabb: *b,
            color_rgba: [0.28, 0.95, 0.45, 0.95],
        });
    }
    for seg in path.windows(2) {
        prims.push(DebugPrimitive::Line {
            start: [seg[0].x, seg[0].y + 0.15, seg[0].z],
            end: [seg[1].x, seg[1].y + 0.15, seg[1].z],
            color_rgba: [0.25, 0.95, 1.0, 1.0],
        });
    }
    for seg in arc.windows(2) {
        prims.push(DebugPrimitive::Line {
            start: [seg[0].x, seg[0].y, seg[0].z],
            end: [seg[1].x, seg[1].y, seg[1].z],
            color_rgba: [1.0, 0.85, 0.18, 1.0],
        });
    }
    prims.push(DebugPrimitive::Sphere {
        center: [hit_pt.x, hit_pt.y, hit_pt.z],
        radius: 0.35,
        color_rgba: [1.0, 0.25, 0.2, 1.0],
    });
    for seg in ragdoll_pts.windows(2) {
        prims.push(DebugPrimitive::Line {
            start: [seg[0].x + 2.0, seg[0].y, seg[0].z],
            end: [seg[1].x + 2.0, seg[1].y, seg[1].z],
            color_rgba: [0.95, 0.32, 1.0, 1.0],
        });
    }
    let wire = build_debug_wire_vertices(&prims, cam_pos, None);
    let (rep, rgba) = pass.execute_frame(
        &frame,
        &instances,
        &materials,
        &[(floor_sl, 0)],
        &wire,
        &[],
        &[],
        true,
    )?;
    pass.shutdown();
    fs::write(out_png, engine_render::encode_rgba8_png(&rgba, w, h)?)?;
    Ok((rep.vvl_errors, rep.vvl_warnings))
}

pub fn run_phase8c_verify(out_dir: PathBuf) -> Result<()> {
    fs::create_dir_all(&out_dir)?;

    // 1. SAH BVH pruning test (512 volumes).
    let mut sah_bvh = CollisionBvh::new();
    for i in 0..512u32 {
        let x = (i % 16) as f32 * 3.0;
        let z = (i / 16) as f32 * 3.0;
        sah_bvh.insert(
            EntityId::new(i, 1),
            Aabb::new(Vec3::new(x, 0.0, z), Vec3::new(x + 1.0, 2.0, z + 1.0)),
            LAYER_DEFAULT,
        );
    }
    let ro = Vec3::new(-2.0, 1.0, 24.5);
    let rd = Vec3::new(1.0, 0.0, 0.0);
    let (lin_hit, lin_vis) = sah_bvh.raycast_with_stats(ro, rd, 100.0, LAYER_DEFAULT);
    sah_bvh.rebuild_sah();
    let (sah_hit, sah_vis) = sah_bvh.raycast_with_stats(ro, rd, 100.0, LAYER_DEFAULT);
    let sah_match = lin_hit == sah_hit;

    // 2. Kinematic obstacle course (twin-run BLAKE3 determinism).
    let (hf, course_bvh, course_boxes) = build_course();
    let (ha, path, falls, tunnels, steps, slides, slopes, seps) =
        run_motor_course(&hf, &course_bvh);
    let (hb, ..) = run_motor_course(&hf, &course_bvh);
    let twin_ok = ha == hb;

    // 3. 3D weapon-socket capsule sweep hit_query + 1-tick perturbation diff.
    let skel = build_ragdoll_rig();
    let (hits, arc, hit_pt) = run_sweep_test(&skel, 0.0);
    let (miss_hits, ..) = run_sweep_test(&skel, 2.5);
    let perturbed_diff = hits != miss_hits;

    // 4. Joint-limited ragdoll (120 ticks in rapier3d).
    let mut pw = PhysicsWorld::default();
    pw.set_heightfield(&HeightField::flat(17, 17, 1.0, 0.0));
    let corpse = EntityId::new(99, 1);
    pw.spawn_jointed_ragdoll(
        corpse,
        &skel,
        &skel.rest_pose(),
        &Mat4::identity(),
        Vec3::new(3.0, 1.0, 1.5),
        &RagdollProfile::default_humanoid(),
    );
    for _ in 0..120 {
        pw.step(1.0 / 60.0);
    }
    let pts = pw.ragdoll_positions(corpse);
    let min_y = pts.iter().map(|p| p.y).fold(f32::INFINITY, f32::min);
    let mut max_span = 0.0_f32;
    for a in &pts {
        for b in &pts {
            max_span = max_span.max((a - b).magnitude());
        }
    }

    // 5. DebugWire collision overlay screenshot (VVL 0/0).
    let png_path = out_dir.join("phase8c_collision_overlay.png");
    let (vvl_errors, vvl_warnings) =
        render_debug_overlay(&png_path, &course_boxes, &path, &arc, hit_pt, &pts)?;

    if !sah_match
        || sah_vis >= 96
        || !twin_ok
        || falls != 0
        || tunnels != 0
        || steps < 3
        || slides == 0
        || slopes == 0
        || seps == 0
        || hits != 1
        || !perturbed_diff
        || min_y <= -0.5
        || max_span >= 2.5
        || vvl_errors != 0
        || vvl_warnings != 0
    {
        anyhow::bail!(
            "Phase 8-C failed: sah=({sah_match},{sah_vis}), twin={twin_ok}, falls={falls}, \
             tunnels={tunnels}, steps={steps}, slides={slides}, slopes={slopes}, seps={seps}, \
             hits={hits}, diff={perturbed_diff}, rag_y={min_y:.3}, span={max_span:.3}, \
             vvl={vvl_errors}/{vvl_warnings}"
        );
    }

    let report = Phase8cVerifyReport {
        sah_volumes: 512,
        sah_nodes: sah_bvh.node_count(),
        sah_nodes_visited: sah_vis,
        linear_nodes_visited: lin_vis,
        sah_matches_bruteforce: sah_match,
        motor_ticks: 360,
        motor_twin_hashes_match: twin_ok,
        floor_falls: falls,
        wall_tunnelings: tunnels,
        stepped_up_count: steps,
        wall_slide_count: slides,
        slope_rejected_count: slopes,
        actor_separations: seps,
        sweep_hits_registered: hits,
        perturbed_tick_diverged: perturbed_diff,
        ragdoll_bones: pts.len(),
        ragdoll_min_y: min_y,
        ragdoll_max_span_m: max_span,
        overlay_png: png_path.display().to_string(),
        vvl_errors,
        vvl_warnings,
    };
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}
