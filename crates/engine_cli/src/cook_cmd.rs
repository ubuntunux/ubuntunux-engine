use anyhow::{Context, Result};
use clap::Subcommand;
use core_schema::{TextureCookFormat, TextureUsage};
use engine_pipeline::cook_audio::cook_hybrid_bank_file;
use engine_pipeline::cook_tex::{cook_orm_pack_file, cook_png_file};
use std::path::PathBuf;

#[derive(Debug, Subcommand)]
pub enum CookTexArgs {
    /// Cook a PNG texture or `*.pack.json` ORM recipe into Mip-Tail-First DDS.
    Run {
        #[arg(long)]
        source: PathBuf,
        #[arg(long)]
        out_dds: PathBuf,
        #[arg(long, default_value = "albedo")]
        usage: String,
        #[arg(long, default_value = "auto")]
        format: String,
        #[arg(long)]
        srgb: bool,
        #[arg(long)]
        orm_pack: bool,
    },
}

pub fn parse_usage(raw: &str) -> Result<TextureUsage> {
    match raw.to_ascii_lowercase().as_str() {
        "albedo" => Ok(TextureUsage::Albedo),
        "normal" => Ok(TextureUsage::Normal),
        "orm" => Ok(TextureUsage::Orm),
        "mask" => Ok(TextureUsage::Mask),
        "ui" => Ok(TextureUsage::Ui),
        other => anyhow::bail!("unsupported texture usage '{other}' (albedo|normal|orm|mask|ui)"),
    }
}

pub fn parse_format(raw: &str) -> Result<TextureCookFormat> {
    match raw.to_ascii_lowercase().as_str() {
        "auto" => Ok(TextureCookFormat::Auto),
        "bc1" => Ok(TextureCookFormat::Bc1),
        "bc3" => Ok(TextureCookFormat::Bc3),
        "bc4" => Ok(TextureCookFormat::Bc4),
        "bc5" => Ok(TextureCookFormat::Bc5),
        "bc7" => Ok(TextureCookFormat::Bc7),
        "rgba8" => Ok(TextureCookFormat::Rgba8),
        other => {
            anyhow::bail!("unsupported texture format '{other}' (auto|bc1|bc3|bc4|bc5|bc7|rgba8)")
        }
    }
}

pub fn run_cook_tex(
    source: PathBuf,
    out_dds: PathBuf,
    usage: &str,
    format: &str,
    srgb: bool,
    orm_pack: bool,
) -> Result<()> {
    let fmt = parse_format(format)?;
    let report = if orm_pack
        || source
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|s| s.ends_with(".pack.json"))
    {
        cook_orm_pack_file(&source, &out_dds, fmt)
            .with_context(|| format!("failed to cook ORM pack {}", source.display()))?
    } else {
        let u = parse_usage(usage)?;
        cook_png_file(&source, &out_dds, u, fmt, srgb)
            .with_context(|| format!("failed to cook texture {}", source.display()))?
    };
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

pub fn run_cook_audio(bank_spec: PathBuf, out_dir: PathBuf) -> Result<()> {
    let report = cook_hybrid_bank_file(&bank_spec, &out_dir)
        .with_context(|| format!("failed to cook audio bank {}", bank_spec.display()))?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}
