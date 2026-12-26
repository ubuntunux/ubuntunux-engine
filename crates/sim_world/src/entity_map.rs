use core_ids::EntityId;
use slotmap::{SlotMap, new_key_type};

new_key_type! {
    struct SlotKey;
}

#[derive(Clone, Copy, Debug)]
struct LiveBinding {
    ecs_entity: hecs::Entity,
    slot_key: SlotKey,
}

#[derive(Clone, Copy, Debug)]
struct EntitySlot {
    generation: u32,
    live: Option<LiveBinding>,
}

/// Deterministic generational mapping between `core_ids::EntityId` and `hecs::Entity`,
/// backed by `slotmap::SlotMap` and a min-index slot reuse policy so cloning and
/// snapshot restoration preserve exact IDs and future allocation order.
#[derive(Debug)]
pub struct EntityTable {
    slots: Vec<EntitySlot>,
    slot_handles: SlotMap<SlotKey, EntityId>,
    free_list: Vec<u32>,
    alive_count: usize,
}

impl Default for EntityTable {
    fn default() -> Self {
        Self::new()
    }
}

impl EntityTable {
    pub fn new() -> Self {
        Self {
            slots: Vec::new(),
            slot_handles: SlotMap::with_key(),
            free_list: Vec::new(),
            alive_count: 0,
        }
    }

    pub fn alloc(&mut self, ecs_entity: hecs::Entity) -> EntityId {
        let index = if let Some((pos, _)) = self
            .free_list
            .iter()
            .enumerate()
            .min_by_key(|(_, idx)| **idx)
        {
            self.free_list.swap_remove(pos)
        } else {
            let idx = u32::try_from(self.slots.len()).expect("EntityTable slot overflow");
            assert!(idx != u32::MAX, "EntityTable reached u32::MAX");
            self.slots.push(EntitySlot {
                generation: 1,
                live: None,
            });
            idx
        };

        let generation = self.slots[index as usize].generation;
        let id = EntityId::new(index, generation);
        let slot_key = self.slot_handles.insert(id);
        self.slots[index as usize].live = Some(LiveBinding {
            ecs_entity,
            slot_key,
        });
        self.alive_count += 1;
        id
    }

    pub fn free(&mut self, id: EntityId) -> Option<hecs::Entity> {
        if !id.is_valid() {
            return None;
        }
        let slot = self.slots.get_mut(id.index as usize)?;
        if slot.generation != id.generation {
            return None;
        }
        let binding = slot.live.take()?;
        self.slot_handles.remove(binding.slot_key);
        slot.generation = slot.generation.wrapping_add(1).max(1);
        self.free_list.push(id.index);
        self.alive_count -= 1;
        Some(binding.ecs_entity)
    }

    pub fn resolve(&self, id: EntityId) -> Option<hecs::Entity> {
        if !id.is_valid() {
            return None;
        }
        let slot = self.slots.get(id.index as usize)?;
        if slot.generation == id.generation {
            slot.live.map(|b| b.ecs_entity)
        } else {
            None
        }
    }

    pub fn is_alive(&self, id: EntityId) -> bool {
        self.resolve(id).is_some()
    }

    pub fn alive_count(&self) -> usize {
        self.alive_count
    }

    /// Iterates live `(EntityId, hecs::Entity)` pairs in strictly ascending slot index order.
    pub fn iter_canonical(&self) -> impl Iterator<Item = (EntityId, hecs::Entity)> + '_ {
        self.slots.iter().enumerate().filter_map(|(idx, slot)| {
            slot.live
                .map(|b| (EntityId::new(idx as u32, slot.generation), b.ecs_entity))
        })
    }

    pub fn free_list_sorted(&self) -> Vec<u32> {
        let mut sorted = self.free_list.clone();
        sorted.sort_unstable();
        sorted
    }

    pub fn slot_generations(&self) -> Vec<(u32, bool)> {
        self.slots
            .iter()
            .map(|slot| (slot.generation, slot.live.is_some()))
            .collect()
    }

    /// Rebuilds an `EntityTable` with identical slot generations, free list, and
    /// `EntityId` assignments pointing into a freshly populated `dst_ecs`.
    /// Returns `(new_table, Vec<(src_ecs_entity, dst_ecs_entity)>)` in canonical order.
    pub fn rebuild_for_clone(
        &self,
        dst_ecs: &mut hecs::World,
    ) -> (Self, Vec<(hecs::Entity, hecs::Entity)>) {
        let mut new_slots = Vec::with_capacity(self.slots.len());
        let mut new_handles = SlotMap::with_key();
        let mut pairs = Vec::with_capacity(self.alive_count);

        for (idx, slot) in self.slots.iter().enumerate() {
            if let Some(binding) = slot.live {
                let id = EntityId::new(idx as u32, slot.generation);
                let dst_entity = dst_ecs.reserve_entity();
                let slot_key = new_handles.insert(id);
                new_slots.push(EntitySlot {
                    generation: slot.generation,
                    live: Some(LiveBinding {
                        ecs_entity: dst_entity,
                        slot_key,
                    }),
                });
                pairs.push((binding.ecs_entity, dst_entity));
            } else {
                new_slots.push(EntitySlot {
                    generation: slot.generation,
                    live: None,
                });
            }
        }
        dst_ecs.flush();

        let table = Self {
            slots: new_slots,
            slot_handles: new_handles,
            free_list: self.free_list_sorted(),
            alive_count: self.alive_count,
        };
        (table, pairs)
    }
}
