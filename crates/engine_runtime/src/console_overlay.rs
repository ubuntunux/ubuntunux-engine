//! In-game debug console overlay wired directly to `EngineCommand`/`EngineQuery` (`Phase 9-C`).

use core_ids::EntityId;
use core_math::{Transform, Vec3};
use core_schema::{EngineCommand, EngineQuery, UiDrawCmd};
use engine_render::HudTextLabel;
use serde::{Deserialize, Serialize};
use sim_world::SimWorld;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConsoleLineLevel {
    Input,
    Output,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsoleLine {
    pub level: ConsoleLineLevel,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsoleExecReport {
    pub command_dispatched: bool,
    pub query_dispatched: bool,
    pub ok: bool,
    pub output: String,
}

/// Interactive developer console dispatching directly into `SimWorld`'s Command/Query bus.
#[derive(Clone, Debug, Default)]
pub struct DebugConsoleOverlay {
    open: bool,
    pub input_buf: String,
    pub history: Vec<String>,
    pub log: Vec<ConsoleLine>,
}

impl DebugConsoleOverlay {
    const MAX_LOG_LINES: usize = 64;

    pub fn new() -> Self {
        Self::default()
    }

    pub fn toggle(&mut self) -> bool {
        self.open = !self.open;
        self.open
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn set_open(&mut self, open: bool) {
        self.open = open;
    }

    pub fn push_char(&mut self, ch: char) {
        if !ch.is_control() {
            self.input_buf.push(ch);
        }
    }

    pub fn backspace(&mut self) {
        self.input_buf.pop();
    }

    fn push_log(&mut self, level: ConsoleLineLevel, text: impl Into<String>) {
        self.log.push(ConsoleLine {
            level,
            text: text.into(),
        });
        if self.log.len() > Self::MAX_LOG_LINES {
            let excess = self.log.len() - Self::MAX_LOG_LINES;
            self.log.drain(0..excess);
        }
    }

    pub fn submit(&mut self, world: &mut SimWorld) -> ConsoleExecReport {
        let line = std::mem::take(&mut self.input_buf);
        self.execute_line(&line, world)
    }

    pub fn execute_line(&mut self, raw: &str, world: &mut SimWorld) -> ConsoleExecReport {
        let line = raw.trim();
        if line.is_empty() {
            return ConsoleExecReport {
                command_dispatched: false,
                query_dispatched: false,
                ok: true,
                output: String::new(),
            };
        }
        self.history.push(line.to_owned());
        self.push_log(ConsoleLineLevel::Input, format!("> {line}"));

        let report = self.dispatch_inner(line, world);
        if !report.output.is_empty() {
            let lvl = if report.ok {
                ConsoleLineLevel::Output
            } else {
                ConsoleLineLevel::Error
            };
            self.push_log(lvl, report.output.clone());
        }
        report
    }

    fn dispatch_inner(&mut self, line: &str, world: &mut SimWorld) -> ConsoleExecReport {
        let mut parts = line.split_whitespace();
        let verb = parts.next().unwrap_or("");
        match verb {
            "help" => ConsoleExecReport {
                command_dispatched: false,
                query_dispatched: false,
                ok: true,
                output: "cmds: help, clear, world|summary, entities, inspect <idx> <gen>, tuning <grp> <key> <json>, spawn <name> [x y z], despawn <idx> <gen>, cmd <json>, query <json>".to_owned(),
            },
            "clear" => {
                self.log.clear();
                ConsoleExecReport {
                    command_dispatched: false,
                    query_dispatched: false,
                    ok: true,
                    output: String::new(),
                }
            }
            "world" | "summary" => Self::run_query(world, &EngineQuery::WorldSummary),
            "entities" => Self::run_query(world, &EngineQuery::ListEntities),
            "inspect" => match (parts.next(), parts.next()) {
                (Some(i), Some(g)) => match (i.parse::<u32>(), g.parse::<u32>()) {
                    (Ok(index), Ok(generation)) => Self::run_query(
                        world,
                        &EngineQuery::InspectEntity {
                            entity: EntityId::new(index, generation),
                        },
                    ),
                    _ => Self::err("inspect expects integer <idx> <gen>"),
                },
                _ => Self::err("usage: inspect <idx> <gen>"),
            },
            "tuning" => match (parts.next(), parts.next(), parts.next()) {
                (Some(group), Some(key), Some(val_str)) => {
                    match serde_json::from_str::<serde_json::Value>(val_str) {
                        Ok(value) => Self::run_cmd(
                            world,
                            &EngineCommand::SetTuningParam {
                                group: group.to_owned(),
                                key: key.to_owned(),
                                value,
                            },
                        ),
                        Err(e) => Self::err(format!("invalid JSON value: {e}")),
                    }
                }
                _ => Self::err("usage: tuning <group> <key> <json_val>"),
            },
            "spawn" => {
                let Some(name) = parts.next() else {
                    return Self::err("usage: spawn <name> [x y z]");
                };
                let x = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0.0);
                let y = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0.0);
                let z = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0.0);
                Self::run_cmd(
                    world,
                    &EngineCommand::SpawnActor {
                        name: name.to_owned(),
                        archetype: None,
                        transform: Transform::from_position(Vec3::new(x, y, z)),
                    },
                )
            }
            "despawn" => match (parts.next(), parts.next()) {
                (Some(i), Some(g)) => match (i.parse::<u32>(), g.parse::<u32>()) {
                    (Ok(index), Ok(generation)) => Self::run_cmd(
                        world,
                        &EngineCommand::DespawnActor {
                            entity: EntityId::new(index, generation),
                        },
                    ),
                    _ => Self::err("despawn expects integer <idx> <gen>"),
                },
                _ => Self::err("usage: despawn <idx> <gen>"),
            },
            "cmd" => {
                let json_str = line.strip_prefix("cmd").unwrap_or("").trim();
                match serde_json::from_str::<EngineCommand>(json_str) {
                    Ok(cmd) => Self::run_cmd(world, &cmd),
                    Err(e) => Self::err(format!("invalid EngineCommand JSON: {e}")),
                }
            }
            "query" => {
                let json_str = line.strip_prefix("query").unwrap_or("").trim();
                match serde_json::from_str::<EngineQuery>(json_str) {
                    Ok(q) => Self::run_query(world, &q),
                    Err(e) => Self::err(format!("invalid EngineQuery JSON: {e}")),
                }
            }
            other => Self::err(format!("unknown console command '{other}' (try 'help')")),
        }
    }

    fn err(msg: impl Into<String>) -> ConsoleExecReport {
        ConsoleExecReport {
            command_dispatched: false,
            query_dispatched: false,
            ok: false,
            output: msg.into(),
        }
    }

    fn run_cmd(world: &mut SimWorld, cmd: &EngineCommand) -> ConsoleExecReport {
        let receipt = world.apply_command(0, cmd);
        let output = serde_json::to_string(&receipt).unwrap_or_else(|_| "{}".to_owned());
        ConsoleExecReport {
            command_dispatched: true,
            query_dispatched: false,
            ok: receipt.applied,
            output,
        }
    }

    fn run_query(world: &SimWorld, query: &EngineQuery) -> ConsoleExecReport {
        let resp = world.query(query);
        let output = serde_json::to_string(&resp).unwrap_or_else(|_| "{}".to_owned());
        ConsoleExecReport {
            command_dispatched: false,
            query_dispatched: true,
            ok: true,
            output,
        }
    }

    /// Emits translucent backdrop quads and text labels for the native `1.0x` UI overlay pass.
    pub fn render_ui_commands(
        &self,
        viewport_w: f32,
        viewport_h: f32,
    ) -> (Vec<UiDrawCmd>, Vec<HudTextLabel>) {
        if !self.open {
            return (Vec::new(), Vec::new());
        }
        let panel_h = (viewport_h * 0.42).max(160.0);
        let quads = vec![
            UiDrawCmd {
                rect_xywh: [0.0, 0.0, viewport_w, panel_h],
                uv_rect: [0.0, 0.0, 1.0, 1.0],
                color_rgba: [0.04, 0.05, 0.08, 0.86],
                texture: None,
                layer: 200,
            },
            UiDrawCmd {
                rect_xywh: [0.0, panel_h - 26.0, viewport_w, 26.0],
                uv_rect: [0.0, 0.0, 1.0, 1.0],
                color_rgba: [0.09, 0.11, 0.16, 0.94],
                texture: None,
                layer: 201,
            },
        ];
        let mut labels = Vec::new();
        let line_h = 18.0_f32;
        let max_rows = ((panel_h - 36.0) / line_h).max(1.0) as usize;
        let start = self.log.len().saturating_sub(max_rows);
        for (row, entry) in self.log[start..].iter().enumerate() {
            let color = match entry.level {
                ConsoleLineLevel::Input => [0.95, 0.85, 0.42, 1.0],
                ConsoleLineLevel::Output => [0.88, 0.92, 0.96, 1.0],
                ConsoleLineLevel::Error => [1.0, 0.42, 0.38, 1.0],
            };
            labels.push(HudTextLabel {
                text: entry.text.chars().take(96).collect(),
                x_px: 10.0,
                y_px: 10.0 + row as f32 * line_h,
                color_rgba: color,
            });
        }
        labels.push(HudTextLabel {
            text: format!("> {}_", self.input_buf),
            x_px: 10.0,
            y_px: panel_h - 20.0,
            color_rgba: [1.0, 0.92, 0.55, 1.0],
        });
        (quads, labels)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_console_dispatches_commands_queries_and_emits_ui() {
        let mut world = SimWorld::default();
        let mut con = DebugConsoleOverlay::new();
        assert!(!con.is_open());
        assert!(con.toggle());

        let r_spawn = con.execute_line("spawn hero 1.0 0.0 2.0", &mut world);
        assert!(r_spawn.command_dispatched && r_spawn.ok);
        assert_eq!(world.entity_count(), 1);

        let r_tune = con.execute_line("tuning combat hitstop_ticks 4", &mut world);
        assert!(r_tune.command_dispatched && r_tune.ok);

        let r_ent = con.execute_line("entities", &mut world);
        assert!(r_ent.query_dispatched && r_ent.ok);
        assert!(r_ent.output.contains("\"entities\""));

        let r_sum = con.execute_line("world", &mut world);
        assert!(r_sum.query_dispatched && r_sum.ok);

        let (quads, labels) = con.render_ui_commands(640.0, 360.0);
        assert_eq!(quads.len(), 2);
        assert!(labels.len() >= 2);
    }
}
