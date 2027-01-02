//! Pure-Rust `gilrs` gamepad polling, raw mouse delta accumulator, and rebindable
//! action aggregator emitting deterministic `(Tick, PlayerId, InputFrame)` (`Phase 9-B`).

use crate::runner_types::{InputEvent, RuntimeKey};
use gilrs::{Axis, Button, Event, EventType, Gilrs};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sim_world::InputFrame;
use std::collections::{BTreeMap, BTreeSet};

/// Logical mouse button identifiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseButtonKind {
    Left,
    Right,
    Middle,
}

impl MouseButtonKind {
    pub fn from_u8(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Left),
            1 => Some(Self::Right),
            2 => Some(Self::Middle),
            _ => None,
        }
    }
}

/// Logical player actions mapped onto [`InputFrame`] button bitflags.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum InputAction {
    LightAttack,
    HeavyAttack,
    Dodge,
    Guard,
    Jump,
    Interact,
}

impl InputAction {
    pub fn to_bit(self) -> u32 {
        match self {
            Self::LightAttack => InputFrame::BTN_LIGHT_ATTACK,
            Self::HeavyAttack => InputFrame::BTN_HEAVY_ATTACK,
            Self::Dodge => InputFrame::BTN_DODGE,
            Self::Guard => InputFrame::BTN_GUARD,
            Self::Jump => InputFrame::BTN_JUMP,
            Self::Interact => InputFrame::BTN_INTERACT,
        }
    }
}

/// Rebindable keyboard, mouse button, and gamepad action bindings.
#[derive(Clone, Debug, PartialEq)]
pub struct ActionRebindTable {
    pub mouse_sensitivity: f32,
    pub stick_deadzone: f32,
    pub key_bindings: BTreeMap<RuntimeKey, InputAction>,
    pub mouse_bindings: BTreeMap<MouseButtonKind, InputAction>,
    pub pad_bindings: BTreeMap<String, InputAction>,
}

impl Default for ActionRebindTable {
    fn default() -> Self {
        let mut key_bindings = BTreeMap::new();
        key_bindings.insert(RuntimeKey::J, InputAction::LightAttack);
        key_bindings.insert(RuntimeKey::K, InputAction::HeavyAttack);
        key_bindings.insert(RuntimeKey::L, InputAction::Dodge);
        key_bindings.insert(RuntimeKey::ShiftLeft, InputAction::Guard);
        key_bindings.insert(RuntimeKey::Space, InputAction::Jump);
        key_bindings.insert(RuntimeKey::U, InputAction::Interact);

        let mut mouse_bindings = BTreeMap::new();
        mouse_bindings.insert(MouseButtonKind::Left, InputAction::LightAttack);
        mouse_bindings.insert(MouseButtonKind::Right, InputAction::HeavyAttack);
        mouse_bindings.insert(MouseButtonKind::Middle, InputAction::Guard);

        let mut pad_bindings = BTreeMap::new();
        pad_bindings.insert("south".to_owned(), InputAction::Jump);
        pad_bindings.insert("east".to_owned(), InputAction::Dodge);
        pad_bindings.insert("west".to_owned(), InputAction::LightAttack);
        pad_bindings.insert("north".to_owned(), InputAction::HeavyAttack);
        pad_bindings.insert("left_bumper".to_owned(), InputAction::Guard);
        pad_bindings.insert("right_bumper".to_owned(), InputAction::Interact);

        Self {
            mouse_sensitivity: 0.0025,
            stick_deadzone: 0.15,
            key_bindings,
            mouse_bindings,
            pad_bindings,
        }
    }
}

impl ActionRebindTable {
    pub fn rebind_pad(&mut self, button_name: impl Into<String>, action: InputAction) {
        self.pad_bindings.insert(button_name.into(), action);
    }

    pub fn filter_stick(&self, x: f32, y: f32) -> [f32; 2] {
        let mag = (x * x + y * y).sqrt();
        if mag < self.stick_deadzone {
            [0.0, 0.0]
        } else {
            let scaled =
                ((mag - self.stick_deadzone) / (1.0 - self.stick_deadzone)).clamp(0.0, 1.0) / mag;
            [x * scaled, y * scaled]
        }
    }
}

/// Accumulates raw mouse motion deltas between fixed simulation ticks.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RawMouseAccumulator {
    pending_dx: f32,
    pending_dy: f32,
    pub yaw_rad: f32,
    pub pitch_rad: f32,
}

impl RawMouseAccumulator {
    pub fn add_delta(&mut self, dx: f32, dy: f32) {
        self.pending_dx += dx;
        self.pending_dy += dy;
    }

    pub fn consume_into_angles(&mut self, sensitivity: f32) -> (f32, f32) {
        self.yaw_rad += self.pending_dx * sensitivity;
        self.pitch_rad = (self.pitch_rad - self.pending_dy * sensitivity).clamp(-1.35, 1.35);
        self.pending_dx = 0.0;
        self.pending_dy = 0.0;
        (self.yaw_rad, self.pitch_rad)
    }
}

/// Pure-Rust `gilrs` gamepad poller with headless CI safe fallback.
pub struct GamepadPoller {
    gilrs: Option<Gilrs>,
    pub headless_fallback: bool,
    pub left_stick: [f32; 2],
    pub right_stick: [f32; 2],
    pub pressed_buttons: BTreeSet<String>,
}

impl Default for GamepadPoller {
    fn default() -> Self {
        Self::new()
    }
}

fn button_to_name(btn: Button) -> Option<&'static str> {
    match btn {
        Button::South => Some("south"),
        Button::East => Some("east"),
        Button::West => Some("west"),
        Button::North => Some("north"),
        Button::LeftTrigger => Some("left_bumper"),
        Button::RightTrigger => Some("right_bumper"),
        Button::Start => Some("start"),
        _ => None,
    }
}

impl GamepadPoller {
    pub fn new() -> Self {
        match Gilrs::new() {
            Ok(g) => Self {
                gilrs: Some(g),
                headless_fallback: false,
                left_stick: [0.0, 0.0],
                right_stick: [0.0, 0.0],
                pressed_buttons: BTreeSet::new(),
            },
            Err(_) => Self {
                gilrs: None,
                headless_fallback: true,
                left_stick: [0.0, 0.0],
                right_stick: [0.0, 0.0],
                pressed_buttons: BTreeSet::new(),
            },
        }
    }

    pub fn poll(&mut self) {
        let Some(ref mut gilrs) = self.gilrs else {
            return;
        };
        while let Some(Event { event, .. }) = gilrs.next_event() {
            match event {
                EventType::AxisChanged(Axis::LeftStickX, v, _) => self.left_stick[0] = v,
                EventType::AxisChanged(Axis::LeftStickY, v, _) => self.left_stick[1] = v,
                EventType::AxisChanged(Axis::RightStickX, v, _) => self.right_stick[0] = v,
                EventType::AxisChanged(Axis::RightStickY, v, _) => self.right_stick[1] = v,
                EventType::ButtonPressed(btn, _) => {
                    if let Some(name) = button_to_name(btn) {
                        self.pressed_buttons.insert(name.to_owned());
                    }
                }
                EventType::ButtonReleased(btn, _) => {
                    if let Some(name) = button_to_name(btn) {
                        self.pressed_buttons.remove(name);
                    }
                }
                _ => {}
            }
        }
    }

    pub fn inject_synthetic_stick(&mut self, lx: f32, ly: f32) {
        self.left_stick = [lx.clamp(-1.0, 1.0), ly.clamp(-1.0, 1.0)];
    }

    pub fn inject_synthetic_button(&mut self, name: impl Into<String>, pressed: bool) {
        let s = name.into();
        if pressed {
            self.pressed_buttons.insert(s);
        } else {
            self.pressed_buttons.remove(&s);
        }
    }
}

/// Combines keyboard, raw mouse delta, and `gilrs` gamepad state into deterministic [`InputFrame`]s.
pub struct InputAggregator {
    pub player_id: u32,
    pub rebind: ActionRebindTable,
    keys_down: BTreeSet<RuntimeKey>,
    mouse_down: BTreeSet<MouseButtonKind>,
    pub mouse: RawMouseAccumulator,
    pub gamepad: GamepadPoller,
    ignore_os_input: bool,
}

impl InputAggregator {
    pub fn new(player_id: u32) -> Self {
        Self {
            player_id,
            rebind: ActionRebindTable::default(),
            keys_down: BTreeSet::new(),
            mouse_down: BTreeSet::new(),
            mouse: RawMouseAccumulator::default(),
            gamepad: GamepadPoller::new(),
            ignore_os_input: false,
        }
    }

    pub fn set_ignore_os_input(&mut self, ignore: bool) {
        self.ignore_os_input = ignore;
        if ignore {
            self.keys_down.clear();
            self.mouse_down.clear();
            self.mouse = RawMouseAccumulator::default();
        }
    }

    pub fn on_input_event(&mut self, event: InputEvent) {
        if self.ignore_os_input {
            return;
        }
        match event {
            InputEvent::Key { key, pressed } => {
                if pressed {
                    self.keys_down.insert(key);
                } else {
                    self.keys_down.remove(&key);
                }
            }
            InputEvent::MouseDelta { dx, dy } => self.mouse.add_delta(dx, dy),
            InputEvent::MouseButton { button, pressed } => {
                if let Some(kind) = MouseButtonKind::from_u8(button) {
                    if pressed {
                        self.mouse_down.insert(kind);
                    } else {
                        self.mouse_down.remove(&kind);
                    }
                }
            }
            InputEvent::FocusChanged { focused: false } => {
                self.keys_down.clear();
                self.mouse_down.clear();
            }
            _ => {}
        }
    }

    pub fn sample_frame(&mut self, tick: u64) -> InputFrame {
        if self.ignore_os_input {
            self.mouse = RawMouseAccumulator::default();
            return InputFrame {
                tick,
                player_id: self.player_id,
                move_xz: [0.0, 0.0],
                aim_yaw_rad: 0.0,
                buttons: 0,
            };
        }
        self.gamepad.poll();
        let mut mx = 0.0_f32;
        let mut mz = 0.0_f32;
        if self.keys_down.contains(&RuntimeKey::D) || self.keys_down.contains(&RuntimeKey::Right) {
            mx += 1.0;
        }
        if self.keys_down.contains(&RuntimeKey::A) || self.keys_down.contains(&RuntimeKey::Left) {
            mx -= 1.0;
        }
        if self.keys_down.contains(&RuntimeKey::W) || self.keys_down.contains(&RuntimeKey::Up) {
            mz += 1.0;
        }
        if self.keys_down.contains(&RuntimeKey::S) || self.keys_down.contains(&RuntimeKey::Down) {
            mz -= 1.0;
        }
        let pad_l = self
            .rebind
            .filter_stick(self.gamepad.left_stick[0], self.gamepad.left_stick[1]);
        mx += pad_l[0];
        mz += pad_l[1];
        let len = (mx * mx + mz * mz).sqrt();
        if len > 1.0 {
            mx /= len;
            mz /= len;
        }

        let pad_r = self
            .rebind
            .filter_stick(self.gamepad.right_stick[0], self.gamepad.right_stick[1]);
        let (yaw_rad, _) = self
            .mouse
            .consume_into_angles(self.rebind.mouse_sensitivity);
        self.mouse.yaw_rad += pad_r[0] * 0.04;
        let aim_yaw_rad = yaw_rad + pad_r[0] * 0.04;

        let mut buttons = 0_u32;
        for key in &self.keys_down {
            if let Some(act) = self.rebind.key_bindings.get(key) {
                buttons |= act.to_bit();
            }
        }
        for mb in &self.mouse_down {
            if let Some(act) = self.rebind.mouse_bindings.get(mb) {
                buttons |= act.to_bit();
            }
        }
        for pb in &self.gamepad.pressed_buttons {
            if let Some(act) = self.rebind.pad_bindings.get(pb) {
                buttons |= act.to_bit();
            }
        }

        InputFrame {
            tick,
            player_id: self.player_id,
            move_xz: [mx, mz],
            aim_yaw_rad,
            buttons,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aggregator_merges_mouse_delta_and_rebound_gamepad_into_input_frame() {
        let mut agg = InputAggregator::new(1);
        agg.rebind.rebind_pad("south", InputAction::Dodge);
        agg.on_input_event(InputEvent::MouseDelta {
            dx: 100.0,
            dy: -20.0,
        });
        agg.gamepad.inject_synthetic_stick(0.8, 0.6);
        agg.gamepad.inject_synthetic_button("south", true);
        let frame = agg.sample_frame(42);
        assert_eq!(frame.tick, 42);
        assert_eq!(frame.player_id, 1);
        assert!((frame.aim_yaw_rad - 0.25).abs() < 1e-4);
        assert_ne!(frame.buttons & InputFrame::BTN_DODGE, 0);
        let mag = (frame.move_xz[0].powi(2) + frame.move_xz[1].powi(2)).sqrt();
        assert!(mag > 0.7 && mag <= 1.0001);
    }

    #[test]
    fn ignore_os_input_blocks_keys_and_mouse_sampling() {
        let mut agg = InputAggregator::new(2);
        agg.on_input_event(InputEvent::Key {
            key: RuntimeKey::W,
            pressed: true,
        });
        agg.on_input_event(InputEvent::MouseDelta { dx: 40.0, dy: 10.0 });
        agg.set_ignore_os_input(true);
        agg.on_input_event(InputEvent::Key {
            key: RuntimeKey::D,
            pressed: true,
        });
        agg.on_input_event(InputEvent::MouseDelta { dx: 50.0, dy: 0.0 });
        agg.gamepad.inject_synthetic_stick(1.0, 1.0);
        agg.gamepad.inject_synthetic_button("south", true);
        let frame = agg.sample_frame(7);
        assert_eq!(frame.tick, 7);
        assert_eq!(frame.player_id, 2);
        assert_eq!(frame.move_xz, [0.0, 0.0]);
        assert_eq!(frame.aim_yaw_rad, 0.0);
        assert_eq!(frame.buttons, 0);
    }
}
