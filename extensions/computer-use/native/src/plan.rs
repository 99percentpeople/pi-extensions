use crate::protocol::{Chord, Motion, Rect, Step};
use anyhow::{Result, bail, ensure};
use std::time::{Duration, Instant};

pub fn contains(monitors: &[Rect], x: i16, y: i16) -> bool {
    monitors.iter().any(|m| {
        (0..i32::from(m.width)).contains(&(x as i32 - m.x as i32))
            && (0..i32::from(m.height)).contains(&(y as i32 - m.y as i32))
    })
}

impl Motion {
    fn valid(&self) -> bool {
        self.samples.len() < 240
            && self.end_us <= 5_000_000
            && self
                .samples
                .iter()
                .all(|&(us, t)| us <= self.end_us && (0.0..=1.0).contains(&t))
            && self
                .samples
                .windows(2)
                .all(|pair| pair[0].0 <= pair[1].0 && pair[0].1 <= pair[1].1)
    }

    // Follow the host's schedule from the live pointer, skipping gaps between
    // displays. Each platform's wait checks for cancellation and a revoked lease.
    pub fn play(
        &self,
        from: (i16, i16),
        to: (i16, i16),
        monitors: &[Rect],
        mut frame: impl FnMut(Instant, Option<(i16, i16)>) -> Result<()>,
    ) -> Result<()> {
        let (x, y) = (f64::from(from.0), f64::from(from.1));
        let (dx, dy) = (f64::from(to.0) - x, f64::from(to.1) - y);
        if dx.hypot(dy) < f64::from(self.min_distance) {
            return Ok(());
        }
        let start = Instant::now();
        let at = |us: u32| start + Duration::from_micros(us.into());
        for &(us, t) in &self.samples {
            let px = (x + dx * t).round() as i16;
            let py = (y + dy * t).round() as i16;
            if contains(monitors, px, py) {
                frame(at(us), Some((px, py)))?;
            }
        }
        frame(at(self.end_us), None)
    }
}

// Validate the complete plan before the first press. Each drag can expand to
// three wire steps. Chords are checked against the target platform's key map.
pub fn validate(
    steps: &[Step],
    monitors: &[Rect],
    sequence: bool,
    chord_check: impl Fn(&Chord) -> Result<()>,
) -> Result<()> {
    ensure!(
        !steps.is_empty() && steps.len() <= 384,
        "Invalid input length"
    );
    let mut held = None;
    for step in steps {
        ensure!(
            held.is_none()
                || matches!(
                    step,
                    Step::Move(_) | Step::Wait { .. } | Step::Mouseup { .. }
                ),
            "Button still held"
        );
        match step {
            Step::Wait { ms } => ensure!(sequence && *ms <= 5000, "Invalid wait"),
            Step::Mouseup { button } => {
                ensure!(held.take() == Some(*button), "Unmatched button release")
            }
            Step::Key { chord, .. } => chord_check(chord)?,
            Step::Type {
                text,
                type_delay_ms,
                ..
            } => ensure!(
                !text.is_empty()
                    && text.encode_utf16().count() <= 1024
                    && type_delay_ms.unwrap_or(0) <= 1000
                    && !text.chars().any(|ch| ch.is_control() && ch != '\n'),
                "Invalid literal text"
            ),
            Step::Click(p) | Step::Move(p) | Step::Scroll(p) | Step::Mousedown(p) => {
                match (p.x, p.y) {
                    (Some(x), Some(y)) => {
                        ensure!(contains(monitors, x, y), "Point is outside all monitors")
                    }
                    (None, None) if sequence && !matches!(step, Step::Move(_)) => {}
                    _ => bail!("Invalid pointer target"),
                }
                ensure!(
                    p.motion.as_ref().is_none_or(|m| p.x.is_some() && m.valid())
                        && p.hold_ms.unwrap_or(0) <= 5000
                        && (1..=2).contains(&p.count),
                    "Invalid motion or click"
                );
                if matches!(step, Step::Scroll(_)) {
                    ensure!(
                        (1..=50).contains(&p.delta.unwrap_or(0).unsigned_abs()),
                        "Invalid scroll delta"
                    );
                }
                if matches!(step, Step::Mousedown(_)) {
                    held = Some(p.button);
                }
                ensure!(
                    p.modifiers.len() <= 3
                        && (p.modifiers.is_empty() || !matches!(step, Step::Move(_))),
                    "Invalid pointer modifiers"
                );
                for (index, name) in p.modifiers.iter().enumerate() {
                    ensure!(
                        matches!(name.as_str(), "shift" | "ctrl" | "alt")
                            && !p.modifiers[..index].contains(name),
                        "Invalid pointer modifiers"
                    );
                }
            }
        }
    }
    ensure!(held.is_none(), "Missing button release");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn apply_host_offsets_from_live_pointer_without_crossing_monitor_gaps() {
        let mut motion = Motion {
            samples: vec![(0, 0.25), (15, 0.5), (40, 0.75)],
            end_us: 70,
            min_distance: 8,
        };
        let screens = [
            Rect {
                x: -20,
                y: 0,
                width: 15,
                height: 20,
            },
            Rect {
                x: 5,
                y: 0,
                width: 16,
                height: 20,
            },
        ];
        let mut frames = Vec::new();
        assert!(motion.valid());
        motion
            .play((-20, 10), (20, 10), &screens, |at, p| {
                frames.push((at, p));
                Ok(())
            })
            .unwrap();
        assert_eq!(frames.len(), 3);
        assert_eq!(frames[0].1, Some((-10, 10)));
        assert_eq!(frames[1].1, Some((10, 10)));
        assert_eq!(frames[1].0 - frames[0].0, Duration::from_micros(40));
        assert_eq!(frames[2].0 - frames[0].0, Duration::from_micros(70));
        assert_eq!(frames[2].1, None);
        motion
            .play((19, 10), (20, 10), &screens, |_, _| panic!())
            .unwrap();
        motion.samples[1] = (65, 0.5);
        assert!(!motion.valid());
        motion.samples[1] = (15, 1.1);
        assert!(!motion.valid());
    }

    #[test]
    fn check_the_entire_drag_before_the_first_press() {
        let screens = [Rect {
            x: -80,
            y: 20,
            width: 100,
            height: 70,
        }];
        let mut steps = json!([
            {"action":"mousedown", "button":"left", "x":-80,"y":20,"count":1, "modifiers":["shift"]},
            {"action":"move", "button":"left", "x":19,"y":89,"count":1, "motion":{"samples":[[0,0.5]],"endUs":1000,"minDistance":0}},
            {"action":"mouseup", "button":"left"}
        ]);
        let check = |v: &serde_json::Value| {
            let plan: Vec<Step> = serde_json::from_value(v.clone()).unwrap();
            validate(&plan, &screens, true, |_| Ok(()))
        };
        assert!(check(&steps).is_ok());
        steps[1]["x"] = 20.into();
        assert!(check(&steps).is_err());
        steps[1]["x"] = 19.into();
        steps[2]["button"] = "middle".into();
        assert!(check(&steps).is_err());
        steps.as_array_mut().unwrap().pop();
        assert!(check(&steps).is_err());
    }
}
