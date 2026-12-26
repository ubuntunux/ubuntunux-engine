use crate::world::SimWorld;
use core_schema::{CommandReceipt, Diagnostic};

/// Immutable deep snapshot of a `SimWorld` enabling instant 1-click rollback.
#[derive(Clone, Debug)]
pub struct WorldSnapshot {
    pub(crate) world: SimWorld,
    pub captured_tick: u64,
    pub state_hash: String,
}

/// Side-effect-free speculative simulation report returned by `SimWorld::dry_run`.
#[derive(Clone, Debug)]
pub struct DryRunReport {
    pub pre_tick: u64,
    pub post_tick: u64,
    pub pre_hash: String,
    pub post_hash: String,
    pub entity_count_before: usize,
    pub entity_count_after: usize,
    pub receipts: Vec<CommandReceipt>,
    pub diagnostics: Vec<Diagnostic>,
}
