use crate::protocol::{Action, Chord, Motion, Rect, Request, Step, Window};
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

// The host resolves every override against the same desktop snapshot. Null
// entries inherit the batch guard, never the previous step's window.
#[derive(Default)]
pub struct Targets<'a> {
    pub default: Option<&'a Window>,
    overrides: Option<&'a [Option<Window>]>,
    pub auto_activate: bool,
}
impl<'a> Targets<'a> {
    pub fn fixed(default: Option<&'a Window>) -> Self {
        Self {
            default,
            ..Self::default()
        }
    }
    pub fn at(&self, i: usize) -> Option<&'a Window> {
        self.overrides.and_then(|v| v[i].as_ref()).or(self.default)
    }
}
impl Request {
    pub fn input_steps(&self) -> Result<(&[Step], bool)> {
        match &self.action {
            Action::Input(step) => Ok((std::slice::from_ref(step), false)),
            Action::Sequence { steps, .. } => Ok((steps, true)),
            _ => bail!("Not an input request"),
        }
    }
    pub fn targets(&self, check: impl Fn(&Window) -> Result<()>) -> Result<Targets<'_>> {
        let mut targets = Targets::fixed(self.guard.as_ref());
        if let Some(w) = targets.default {
            check(w)?;
        }
        if let Action::Sequence {
            steps,
            step_guards,
            auto_activate,
        } = &self.action
        {
            targets.auto_activate = *auto_activate;
            targets.overrides = step_guards.as_deref();
            ensure!(
                steps.len() <= 384 && step_guards.as_ref().is_none_or(|v| v.len() == steps.len()),
                "Invalid step guards"
            );
            let mut seen = std::collections::HashMap::new();
            if let Some(w) = targets.default {
                seen.insert(&w.id, w);
            }
            let mut held = None;
            for (i, step) in steps.iter().enumerate() {
                let guard = targets.at(i);
                if matches!(step, Step::Wait { .. }) {
                    ensure!(
                        step_guards.as_ref().is_none_or(|v| v[i].is_none()),
                        "Unexpected wait guard"
                    );
                    continue;
                }
                ensure!(
                    step_guards.is_none() || guard.is_some(),
                    "Missing step guard"
                );
                if let Some(w) = guard {
                    if let Some(previous) = seen.insert(&w.id, w) {
                        ensure!(previous == w, "Conflicting window snapshots");
                    } else if let Err(e) = check(w) {
                        bail!("Step {}: {e}", i + 1);
                    }
                }
                ensure!(
                    held.is_none_or(|w| guard == Some(w)),
                    "Cannot switch windows during a drag"
                );
                match step {
                    Step::Mousedown(_) => held = guard,
                    Step::Mouseup { .. } => held = None,
                    Step::Key { .. } | Step::Type { .. } => ensure!(
                        !*auto_activate || guard.is_some(),
                        "Activation requires a keyboard target"
                    ),
                    _ => (),
                }
            }
        }
        Ok(targets)
    }
}

// Ask the OS at most once. Wait only on observations, never repeat a key or
// redirect it to whatever window happened to receive focus instead.
pub fn prepare_keyboard(
    allowed: bool,
    mut ready: impl FnMut() -> Result<bool>,
    activate: impl FnOnce() -> Result<()>,
) -> Result<()> {
    if ready()? {
        return Ok(());
    }
    ensure!(
        allowed,
        "Focus changed. Window activation is disabled for this session."
    );
    activate()?;
    let deadline = Instant::now() + Duration::from_millis(600);
    let mut previous = false;
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
        let current = ready()?;
        if current && previous {
            return Ok(());
        }
        previous = current;
    }
    bail!("Cannot confirm keyboard target after activation. Observe again.")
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
    fn keyboard_activation_is_opt_in_and_only_observations_repeat() {
        assert!(prepare_keyboard(false, || Ok(false), || panic!()).is_err());
        prepare_keyboard(true, || Ok(true), || panic!()).unwrap();
        let mut samples = [false, true, false, true, true].into_iter();
        let mut activations = 0;
        prepare_keyboard(
            true,
            || Ok(samples.next().unwrap()),
            || {
                activations += 1;
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(activations, 1);
        assert_eq!(samples.len(), 0);
        let mut ready = [Ok(false), Err(anyhow::anyhow!("revoked"))].into_iter();
        assert!(prepare_keyboard(true, || ready.next().unwrap(), || Ok(())).is_err());
    }

    #[test]
    fn targets_validate_all_snapshots_and_keep_drags_on_the_press_window() {
        let a = json!({"id":"1","title":"Frame","x":0,"y":0,"width":500,"height":400});
        let b = json!({"id":"2","title":"","x":50,"y":120,"width":120,"height":20});
        let mut batch = json!({"action":"sequence","guard":a,"autoActivate":true,"steps":[
            {"action":"mousedown","button":"left","count":1}, {"action":"wait","ms":10},
            {"action":"move","button":"left","count":1,"x":45,"y":80}, {"action":"mouseup","button":"left"},
            {"action":"type","text":"example"}], "stepGuards":[b,null,b,b,null]});
        let parse =
            |batch: &serde_json::Value| serde_json::from_value::<Request>(batch.clone()).unwrap();
        let req = parse(&batch);
        let targets = req.targets(|_| Ok(())).unwrap();
        assert!(targets.auto_activate);
        assert_eq!(targets.at(0).unwrap().id, "2");
        assert_eq!(targets.at(4).unwrap().id, "1");
        assert!(
            req.targets(|w| {
                ensure!(w.id != "2", "stale");
                Ok(())
            })
            .is_err()
        );
        for guards in [
            json!([b]),
            json!([b, null, null, b, null]),
            json!([b, null, b, a, null]),
            json!([b, b, b, b, null]),
        ] {
            batch["stepGuards"] = guards;
            assert!(parse(&batch).targets(|_| Ok(())).is_err());
        }
        batch["stepGuards"] = json!([b, null, b, b, null]);
        batch["guard"] = serde_json::Value::Null;
        assert!(parse(&batch).targets(|_| Ok(())).is_err());
        batch["stepGuards"][4] = b;
        batch["stepGuards"][4]["width"] = 20.into();
        assert!(parse(&batch).targets(|_| Ok(())).is_err());
        let p = parse(&json!({"action":"prepareKeyboard","guard":a}));
        assert!(matches!(
            p.action,
            Action::PrepareKeyboard {
                auto_activate: false
            }
        ));
    }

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
