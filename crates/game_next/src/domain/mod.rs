//! Pure-CPU schema-derived domain model for `game_next` ("Hearth & Ruin Frontier").
//!
//! Zero GPU, window, audio, filesystem, or OS-clock dependencies.

pub mod balance;
pub mod sim;

use core_schema::{Diagnostic, TuningParamDescriptor, dump_all_schemas};
use engine_runtime::{StudioCurve, StudioCurvePoint, StudioPreset};
use schemars::{JsonSchema, schema_for};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sim_kits::agent_ai::StoryletTone;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ItemCategory {
    Tool,
    Consumable,
    Relic,
    Weapon,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ItemDef {
    pub id: String,
    pub name: String,
    pub category: ItemCategory,
    pub base_value: f32,
    pub stamina_delta: f32,
    pub combat_power: f32,
    pub warmth_rating: f32,
    pub asset_tag: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CraftRecipe {
    pub id: String,
    pub output_item_id: String,
    pub input_item_ids: Vec<String>,
    pub gold_cost: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct EconomyConfig {
    pub starting_gold: f32,
    pub min_price_mult: f32,
    pub max_price_mult: f32,
    pub scarcity_slope: f32,
    pub tax_rate: f32,
    pub target_relics: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FrontierRules {
    pub max_hp: f32,
    pub max_stamina: f32,
    pub fatigue_per_tick: f32,
    pub guardian_base_hp: f32,
    pub guardian_damage: f32,
    pub expedition_days: u32,
    pub ticks_per_day: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct UtilityActionSpec {
    pub id: String,
    pub label: String,
    pub base_capability: f32,
    pub base_goal_weight: f32,
    pub world_anchor: [f32; 3],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StoryletSpec {
    pub id: String,
    pub title: String,
    pub tone: StoryletTone,
    pub gold_delta: f32,
    pub hp_delta: f32,
    pub morale_delta: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FrontierPresetSpec {
    pub id: String,
    pub label: String,
    pub description: String,
    pub economy_scarcity_slope: f32,
    pub combat_guardian_damage: f32,
    pub life_fatigue_rate: f32,
    pub ai_delve_ambition: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FrontierCatalog {
    pub title: String,
    pub version: String,
    pub items: Vec<ItemDef>,
    pub recipes: Vec<CraftRecipe>,
    pub economy: EconomyConfig,
    pub rules: FrontierRules,
    pub utility_actions: Vec<UtilityActionSpec>,
    pub storylets: Vec<StoryletSpec>,
    pub presets: Vec<FrontierPresetSpec>,
}

impl FrontierCatalog {
    pub fn item(&self, id: &str) -> Option<&ItemDef> {
        self.items.iter().find(|i| i.id == id)
    }

    pub fn action(&self, id: &str) -> Option<&UtilityActionSpec> {
        self.utility_actions.iter().find(|a| a.id == id)
    }
}

/// Dynamic supply/demand market state tracking per-item stock levels.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MarketState {
    pub stock: BTreeMap<String, i32>,
    pub total_trades: u32,
    pub net_tax_collected: f32,
}

impl MarketState {
    pub fn from_catalog(catalog: &FrontierCatalog) -> Self {
        let mut stock = BTreeMap::new();
        for item in &catalog.items {
            let init_stock = match item.category {
                ItemCategory::Relic => 1,
                ItemCategory::Weapon => 2,
                ItemCategory::Tool => 3,
                ItemCategory::Consumable => 6,
            };
            stock.insert(item.id.clone(), init_stock);
        }
        Self {
            stock,
            total_trades: 0,
            net_tax_collected: 0.0,
        }
    }

    pub fn price_for(
        &self,
        item: &ItemDef,
        econ: &EconomyConfig,
        scarcity_slope_override: Option<f32>,
    ) -> f32 {
        let slope = scarcity_slope_override.unwrap_or(econ.scarcity_slope);
        let qty = self.stock.get(&item.id).copied().unwrap_or(3) as f32;
        let scarcity = 3.0 - qty;
        let mult = (1.0 + scarcity * slope).clamp(econ.min_price_mult, econ.max_price_mult);
        (item.base_value * mult).max(1.0)
    }

    pub fn record_trade(&mut self, item_id: &str, bought_by_player: bool, tax_paid: f32) {
        let entry = self.stock.entry(item_id.to_owned()).or_insert(3);
        if bought_by_player {
            *entry = (*entry - 1).max(0);
        } else {
            *entry = (*entry + 1).min(12);
        }
        self.total_trades = self.total_trades.saturating_add(1);
        self.net_tax_collected += tax_paid.max(0.0);
    }
}

pub fn parse_frontier_catalog_json(raw: &str) -> Result<FrontierCatalog, String> {
    serde_json::from_str(raw).map_err(|e| format!("failed to parse frontier catalog: {e}"))
}

pub fn default_catalog() -> FrontierCatalog {
    const EMBEDDED: &str = include_str!("../../game_data/frontier_catalog.json");
    parse_frontier_catalog_json(EMBEDDED).expect("embedded frontier_catalog.json must be valid")
}

pub fn validate_frontier_catalog(catalog: &FrontierCatalog) -> Vec<Diagnostic> {
    let mut diags = Vec::new();
    let mut item_ids = BTreeSet::new();
    for item in &catalog.items {
        if !item_ids.insert(item.id.as_str()) {
            diags.push(Diagnostic::error(
                "DUP_ITEM_ID",
                &item.id,
                format!("duplicate item id '{}'", item.id),
                "Rename the duplicate item entry in frontier_catalog.json.",
            ));
        }
        if item.base_value <= 0.0 || !item.base_value.is_finite() {
            diags.push(Diagnostic::error(
                "INVALID_ITEM_VALUE",
                &item.id,
                format!("item '{}' has non-positive base_value", item.id),
                "Set base_value > 0.",
            ));
        }
    }
    for recipe in &catalog.recipes {
        if !item_ids.contains(recipe.output_item_id.as_str()) {
            diags.push(Diagnostic::error(
                "BROKEN_RECIPE_OUTPUT",
                &recipe.id,
                format!("unknown output item '{}'", recipe.output_item_id),
                "Reference an existing item ID.",
            ));
        }
        for inp in &recipe.input_item_ids {
            if !item_ids.contains(inp.as_str()) {
                diags.push(Diagnostic::error(
                    "BROKEN_RECIPE_INPUT",
                    &recipe.id,
                    format!("unknown input item '{inp}'"),
                    "Reference an existing item ID.",
                ));
            }
        }
    }
    if catalog.utility_actions.len() < 3 {
        diags.push(Diagnostic::error(
            "FEW_UTILITY_ACTIONS",
            "utility_actions",
            "catalog must declare at least 3 UtilityBrain actions",
            "Add gather/delve/trade/rest actions.",
        ));
    }
    diags
}

pub fn default_tuning_descriptors(catalog: &FrontierCatalog) -> Vec<TuningParamDescriptor> {
    vec![
        TuningParamDescriptor {
            group: "economy".to_owned(),
            key: "scarcity_slope".to_owned(),
            default_value: json!(catalog.economy.scarcity_slope),
            min_value: Some(0.05),
            max_value: Some(0.80),
            description: "Elasticity of supply/demand market price multiplier.".to_owned(),
        },
        TuningParamDescriptor {
            group: "combat".to_owned(),
            key: "guardian_damage".to_owned(),
            default_value: json!(catalog.rules.guardian_damage),
            min_value: Some(4.0),
            max_value: Some(36.0),
            description: "Base damage dealt by Ruin Guardians per delve clash.".to_owned(),
        },
        TuningParamDescriptor {
            group: "life".to_owned(),
            key: "fatigue_rate".to_owned(),
            default_value: json!(catalog.rules.fatigue_per_tick),
            min_value: Some(0.05),
            max_value: Some(0.80),
            description: "Stamina drain per simulation tick while active.".to_owned(),
        },
        TuningParamDescriptor {
            group: "ai".to_owned(),
            key: "delve_ambition".to_owned(),
            default_value: json!(1.0),
            min_value: Some(0.4),
            max_value: Some(2.0),
            description: "Multiplier on UtilityBrain delve_ruins goal scoring.".to_owned(),
        },
    ]
}

pub fn default_studio_presets(catalog: &FrontierCatalog) -> Vec<StudioPreset> {
    catalog
        .presets
        .iter()
        .map(|p| {
            let mut values = BTreeMap::new();
            values
                .entry("economy".to_owned())
                .or_insert_with(BTreeMap::new)
                .insert("scarcity_slope".to_owned(), json!(p.economy_scarcity_slope));
            values
                .entry("combat".to_owned())
                .or_insert_with(BTreeMap::new)
                .insert(
                    "guardian_damage".to_owned(),
                    json!(p.combat_guardian_damage),
                );
            values
                .entry("life".to_owned())
                .or_insert_with(BTreeMap::new)
                .insert("fatigue_rate".to_owned(), json!(p.life_fatigue_rate));
            values
                .entry("ai".to_owned())
                .or_insert_with(BTreeMap::new)
                .insert("delve_ambition".to_owned(), json!(p.ai_delve_ambition));
            StudioPreset {
                id: p.id.clone(),
                label: p.label.clone(),
                description: p.description.clone(),
                values,
            }
        })
        .collect()
}

pub fn default_studio_curves() -> Vec<StudioCurve> {
    vec![
        StudioCurve {
            id: "ai_delve_drive".to_owned(),
            label: "AI Delve Utility Curve".to_owned(),
            points: vec![
                StudioCurvePoint { x: 0.0, y: 0.20 },
                StudioCurvePoint { x: 0.5, y: 0.78 },
                StudioCurvePoint { x: 1.0, y: 1.40 },
            ],
        },
        StudioCurve {
            id: "market_scarcity_response".to_owned(),
            label: "Market Scarcity Response".to_owned(),
            points: vec![
                StudioCurvePoint { x: 0.0, y: 1.85 },
                StudioCurvePoint { x: 0.5, y: 1.00 },
                StudioCurvePoint { x: 1.0, y: 0.65 },
            ],
        },
    ]
}

pub fn dump_game_next_schemas() -> BTreeMap<String, serde_json::Value> {
    let mut schemas = dump_all_schemas();
    schemas.insert(
        "FrontierCatalog".to_owned(),
        serde_json::to_value(schema_for!(FrontierCatalog)).unwrap_or_default(),
    );
    schemas.insert(
        "MarketState".to_owned(),
        serde_json::to_value(schema_for!(MarketState)).unwrap_or_default(),
    );
    schemas.insert(
        "FrontierBalanceReport".to_owned(),
        serde_json::to_value(schema_for!(sim::FrontierBalanceReport)).unwrap_or_default(),
    );
    schemas
}
