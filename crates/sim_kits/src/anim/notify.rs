//! Generic tag-based `AnimNotify` trigger & ranged event dispatcher (`Phase 8-B`).

use core_schema::AnimEventMarker;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnimNotifyKind {
    Trigger,
    RangeEnter,
    RangeActive,
    RangeExit,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnimNotifyEvent {
    pub name: String,
    pub tag: String,
    pub kind: AnimNotifyKind,
    pub normalized_time: f32,
}

fn crossed(t: f32, prev: f32, curr: f32, dur: f32, wrapped: bool) -> bool {
    if wrapped {
        (t > prev && t <= dur) || (t >= 0.0 && t <= curr)
    } else {
        t > prev && t <= curr
    }
}

fn inside(t: f32, start: f32, end: f32) -> bool {
    t >= start && t <= end
}

/// Evaluates instant (`duration_sec == 0`) and ranged (`duration_sec > 0`) notifies
/// across the tick window `(prev_time_sec, curr_time_sec]`, handling loop wraps cleanly.
pub fn collect_anim_notifies(
    markers: &[AnimEventMarker],
    prev_time_sec: f32,
    curr_time_sec: f32,
    duration_sec: f32,
    wrapped: bool,
) -> Vec<AnimNotifyEvent> {
    let dur = duration_sec.max(1e-6);
    let norm = (curr_time_sec / dur).clamp(0.0, 1.0);
    let mut out = Vec::new();
    for m in markers {
        if m.duration_sec <= 1e-5 {
            if crossed(m.time_sec, prev_time_sec, curr_time_sec, dur, wrapped) {
                out.push(AnimNotifyEvent {
                    name: m.name.clone(),
                    tag: m.tag.clone(),
                    kind: AnimNotifyKind::Trigger,
                    normalized_time: norm,
                });
            }
        } else {
            let start = m.time_sec;
            let end = (m.time_sec + m.duration_sec).min(dur);
            let was_in = inside(prev_time_sec, start, end);
            let is_in = inside(curr_time_sec, start, end);
            if !was_in && is_in {
                out.push(AnimNotifyEvent {
                    name: m.name.clone(),
                    tag: m.tag.clone(),
                    kind: AnimNotifyKind::RangeEnter,
                    normalized_time: norm,
                });
            } else if was_in && is_in {
                out.push(AnimNotifyEvent {
                    name: m.name.clone(),
                    tag: m.tag.clone(),
                    kind: AnimNotifyKind::RangeActive,
                    normalized_time: norm,
                });
            } else if was_in && !is_in {
                out.push(AnimNotifyEvent {
                    name: m.name.clone(),
                    tag: m.tag.clone(),
                    kind: AnimNotifyKind::RangeExit,
                    normalized_time: norm,
                });
            } else if crossed(start, prev_time_sec, curr_time_sec, dur, wrapped) {
                out.push(AnimNotifyEvent {
                    name: m.name.clone(),
                    tag: m.tag.clone(),
                    kind: AnimNotifyKind::RangeEnter,
                    normalized_time: norm,
                });
            }
        }
    }
    out
}
