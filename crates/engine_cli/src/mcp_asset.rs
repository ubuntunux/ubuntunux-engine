use crate::cook_cmd::{parse_format, parse_usage};
use anyhow::{Context, Result};
use core_schema::{AssetManifest, SignedAssetManifest};
use engine_pipeline::asset_db::{AssetDb, ManifestHistoryStore, ScanConfig, scan_directory};
use engine_pipeline::cook_audio::cook_hybrid_bank_file;
use engine_pipeline::cook_shd::{ShaderStage, cook_shader_to_disk, verify_dual_frontend_shaders};
use engine_pipeline::cook_tex::{cook_orm_pack_file, cook_png_file};
use serde_json::{Value, json};
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

/// Runs the stdio JSON-RPC 2.0 MCP asset server, or invokes a single tool in `--call-tool` mode.
pub fn run_mcp_asset(call_tool: Option<String>, args_json: Option<String>) -> Result<()> {
    if let Some(tool_name) = call_tool {
        let args: Value = match args_json {
            Some(raw) => serde_json::from_str(&raw).context("invalid --args-json")?,
            None => json!({}),
        };
        let result = dispatch_tool(&tool_name, &args)?;
        println!("{}", serde_json::to_string_pretty(&result)?);
        return Ok(());
    }

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());

    for line in stdin.lock().lines() {
        let line = line?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(err) => {
                write_rpc(
                    &mut out,
                    json!({
                        "jsonrpc": "2.0",
                        "id": Value::Null,
                        "error": { "code": -32700, "message": format!("parse error: {err}") }
                    }),
                )?;
                continue;
            }
        };
        let id = req.get("id").cloned().unwrap_or(Value::Null);
        let method = req.get("method").and_then(Value::as_str).unwrap_or("");
        if method.starts_with("notifications/") {
            continue;
        }

        let response = match method {
            "initialize" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "ubuntunux-mcp-asset", "version": "0.1.0" }
                }
            }),
            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": { "tools": tool_definitions() }
            }),
            "tools/call" => {
                let params = req.get("params").cloned().unwrap_or_else(|| json!({}));
                let name = params.get("name").and_then(Value::as_str).unwrap_or("");
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                match dispatch_tool(name, &args) {
                    Ok(payload) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [{ "type": "text", "text": serde_json::to_string(&payload)? }],
                            "isError": false
                        }
                    }),
                    Err(err) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [{ "type": "text", "text": err.to_string() }],
                            "isError": true
                        }
                    }),
                }
            }
            other => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": format!("unknown method '{other}'") }
            }),
        };
        write_rpc(&mut out, response)?;
    }
    Ok(())
}

fn write_rpc(out: &mut impl Write, val: Value) -> Result<()> {
    serde_json::to_writer(&mut *out, &val)?;
    out.write_all(b"\n")?;
    out.flush()?;
    Ok(())
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "asset.search",
            "description": "Scan a directory and filter assets by query substring, kind, or tags.",
            "inputSchema": {
                "type": "object",
                "required": ["root"],
                "properties": {
                    "root": { "type": "string" },
                    "query": { "type": "string" },
                    "tags": { "type": "array", "items": { "type": "string" } },
                    "limit": { "type": "integer" }
                }
            }
        },
        {
            "name": "asset.impact_dry_run",
            "description": "Compute multi-hop reverse dependency DAG impact for target asset paths.",
            "inputSchema": {
                "type": "object",
                "required": ["manifest", "targets"],
                "properties": {
                    "manifest": { "type": "string" },
                    "targets": { "type": "array", "items": { "type": "string" } }
                }
            }
        },
        {
            "name": "asset.rollback",
            "description": "List or atomically roll back asset manifest revisions.",
            "inputSchema": {
                "type": "object",
                "required": ["history_dir", "action"],
                "properties": {
                    "history_dir": { "type": "string" },
                    "action": { "type": "string", "enum": ["list", "rollback"] },
                    "revision": { "type": "integer" }
                }
            }
        },
        {
            "name": "texture.inspect_and_cook",
            "description": "Audit PBR ranges, pack optional ORM, and cook Mip-Tail-First BCn/RGBA8 DDS.",
            "inputSchema": {
                "type": "object",
                "required": ["source_path", "out_dds"],
                "properties": {
                    "source_path": { "type": "string" },
                    "out_dds": { "type": "string" },
                    "usage": { "type": "string" },
                    "format": { "type": "string" },
                    "srgb": { "type": "boolean" },
                    "is_orm_pack": { "type": "boolean" }
                }
            }
        },
        {
            "name": "audio.analyze_and_cook",
            "description": "Mix Foley + SuperCollider NRT layers, normalize LUFS, compute telemetry, and emit Ogg + .bank.",
            "inputSchema": {
                "type": "object",
                "required": ["bank_spec_path", "out_dir"],
                "properties": {
                    "bank_spec_path": { "type": "string" },
                    "out_dir": { "type": "string" }
                }
            }
        },
        {
            "name": "shader.verify",
            "description": "Compile Slang + GLSL dual-frontend shaders to SPIR-V and validate with spirq reflection.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "shaders_dir": { "type": "string" }
                }
            }
        },
        {
            "name": "shader.cook",
            "description": "Compile a Slang or GLSL shader and emit portable <name>.spv + <name>.reflect.json sidecars.",
            "inputSchema": {
                "type": "object",
                "required": ["source_path", "out_spv", "out_reflect_json"],
                "properties": {
                    "source_path": { "type": "string" },
                    "out_spv": { "type": "string" },
                    "out_reflect_json": { "type": "string" },
                    "stage": { "type": "string" },
                    "entry_point": { "type": "string" },
                    "include_dirs": { "type": "array", "items": { "type": "string" } }
                }
            }
        },
        {
            "name": "mesh.ingest_raw",
            "description": "Normalize raw mesh via Blender 5.3.1 blender_addon_v2 and emit a 4-view 1.75m turnaround sheet PNG.",
            "inputSchema": {
                "type": "object",
                "required": ["input_path", "out_gltf", "out_sheet_png"],
                "properties": {
                    "input_path": { "type": "string" },
                    "out_gltf": { "type": "string" },
                    "out_sheet_png": { "type": "string" },
                    "target_height_m": { "type": "number" },
                    "max_triangles": { "type": "integer" },
                    "skip_blender": { "type": "boolean" }
                }
            }
        }
    ])
}

fn dispatch_tool(name: &str, args: &Value) -> Result<Value> {
    match name {
        "asset.search" => {
            let root = PathBuf::from(req_str(args, "root")?);
            let query = args.get("query").and_then(Value::as_str).unwrap_or("");
            let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(50) as usize;
            let tags: Vec<String> = args
                .get("tags")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();

            let cfg = ScanConfig {
                compute_content_hash: false,
                ..ScanConfig::new("mcp_search")
            };
            let manifest = scan_directory(&root, &cfg)?;
            let matches: Vec<_> = manifest
                .entries
                .values()
                .filter(|e| {
                    (query.is_empty() || e.logical_path.contains(query))
                        && tags.iter().all(|t| e.tags.iter().any(|et| et == t))
                })
                .take(limit)
                .map(|e| {
                    json!({
                        "logical_path": e.logical_path,
                        "kind": e.kind,
                        "size_bytes": e.size_bytes,
                        "tags": e.tags,
                        "vram_bytes": e.metrics.vram_bytes,
                    })
                })
                .collect();
            Ok(json!({ "count": matches.len(), "matches": matches }))
        }
        "asset.impact_dry_run" => {
            let manifest_path = PathBuf::from(req_str(args, "manifest")?);
            let raw = fs::read_to_string(&manifest_path)?;
            let manifest: AssetManifest = serde_json::from_str::<SignedAssetManifest>(&raw)
                .map(|s| s.manifest)
                .or_else(|_| serde_json::from_str::<AssetManifest>(&raw))?;
            let targets: Vec<String> = args
                .get("targets")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            let report = AssetDb::from_manifest(manifest).impact_dry_run(&targets);
            Ok(serde_json::to_value(report)?)
        }
        "asset.rollback" => {
            let history_dir = PathBuf::from(req_str(args, "history_dir")?);
            let action = req_str(args, "action")?;
            let store = ManifestHistoryStore::open(&history_dir);
            match action {
                "list" => Ok(serde_json::to_value(store.list_revisions()?)?),
                "rollback" => {
                    let rev = args
                        .get("revision")
                        .and_then(Value::as_u64)
                        .context("missing 'revision'")?;
                    let restored = store.rollback_to(rev)?;
                    Ok(json!({
                        "restored_revision": restored.manifest_revision,
                        "entry_count": restored.entries.len()
                    }))
                }
                other => anyhow::bail!("unknown rollback action '{other}'"),
            }
        }
        "texture.inspect_and_cook" => {
            let source = PathBuf::from(req_str(args, "source_path")?);
            let out_dds = PathBuf::from(req_str(args, "out_dds")?);
            let usage = parse_usage(
                args.get("usage")
                    .and_then(Value::as_str)
                    .unwrap_or("albedo"),
            )?;
            let fmt = parse_format(args.get("format").and_then(Value::as_str).unwrap_or("auto"))?;
            let srgb = args.get("srgb").and_then(Value::as_bool).unwrap_or(false);
            let is_orm = args
                .get("is_orm_pack")
                .and_then(Value::as_bool)
                .unwrap_or(false)
                || source.to_string_lossy().ends_with(".pack.json");
            let report = if is_orm {
                cook_orm_pack_file(&source, &out_dds, fmt)?
            } else {
                cook_png_file(&source, &out_dds, usage, fmt, srgb)?
            };
            Ok(serde_json::to_value(report)?)
        }
        "audio.analyze_and_cook" => {
            let spec = PathBuf::from(req_str(args, "bank_spec_path")?);
            let out_dir = PathBuf::from(req_str(args, "out_dir")?);
            let report = cook_hybrid_bank_file(&spec, &out_dir)?;
            Ok(serde_json::to_value(report)?)
        }
        "shader.verify" => {
            let dir = args
                .get("shaders_dir")
                .and_then(Value::as_str)
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("../../ubuntunux_asset_manager/shaders")
                });
            let report = verify_dual_frontend_shaders(&dir)?;
            Ok(serde_json::to_value(report)?)
        }
        "shader.cook" => {
            let src = PathBuf::from(req_str(args, "source_path")?);
            let out_spv = PathBuf::from(req_str(args, "out_spv")?);
            let out_ref = PathBuf::from(req_str(args, "out_reflect_json")?);
            let stage = match args.get("stage").and_then(Value::as_str) {
                Some("vertex") | Some("vert") => Some(ShaderStage::Vertex),
                Some("fragment") | Some("frag") => Some(ShaderStage::Fragment),
                Some("compute") | Some("comp") => Some(ShaderStage::Compute),
                Some(other) => anyhow::bail!("unsupported stage '{other}'"),
                None => None,
            };
            let entry = args.get("entry_point").and_then(Value::as_str);
            let inc_bufs: Vec<PathBuf> = args
                .get("include_dirs")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(PathBuf::from)
                        .collect()
                })
                .unwrap_or_default();
            let inc_refs: Vec<&Path> = inc_bufs.iter().map(PathBuf::as_path).collect();
            let art = cook_shader_to_disk(&src, stage, entry, &inc_refs, &out_spv, &out_ref)?;
            Ok(serde_json::to_value(art)?)
        }
        "mesh.ingest_raw" => {
            let report =
                crate::ingest_cmd::run_ingest_raw_report(crate::ingest_cmd::IngestRawArgs {
                    input: PathBuf::from(req_str(args, "input_path")?),
                    out_gltf: PathBuf::from(req_str(args, "out_gltf")?),
                    target_height_m: args
                        .get("target_height_m")
                        .and_then(Value::as_f64)
                        .unwrap_or(1.75) as f32,
                    max_triangles: args
                        .get("max_triangles")
                        .and_then(Value::as_u64)
                        .unwrap_or(12000) as u32,
                    out_sheet_png: PathBuf::from(req_str(args, "out_sheet_png")?),
                    out_json: None,
                    skip_blender: args
                        .get("skip_blender")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                })?;
            Ok(report)
        }
        other => anyhow::bail!("unknown MCP tool '{other}'"),
    }
}

fn req_str<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .with_context(|| format!("missing string argument '{key}'"))
}
