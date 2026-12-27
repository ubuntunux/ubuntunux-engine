# ubuntunux-engine `assets_src/`

This directory stores authoring source files owned by the `ubuntunux-engine` layer (`ADR-012`).

## Layout & Rules

- Hand-authored `.blend` files live under `assets_src/blender/<domain>/<name>.blend`.
- Procedural generation scripts live under `tools/` (e.g. `tools/build_engine_assets_blender.py`).
- All exports are pinned by `blender_addon_v2.asset_layer.LayerExportContext` into this layer's own mount directories (`assets/`, `shaders/`). Exports outside the owning layer (`..`, absolute paths, or unowned prefixes) are rejected.
- Default engine runtime assets use the `assets/<domain>/engine/...` namespace to prevent accidental collisions with game layers.
- Never write or export into a downstream game project from this layer.
