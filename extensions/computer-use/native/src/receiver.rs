//! Post-input focus is an observation, not proof that the application accepted
//! input. Never attach a previous receiver or return a control's name or value.
use crate::protocol::{Action, Step, WindowOp};
use anyhow::Result;
use serde::Serialize;
use serde_json::Value;
use std::time::{Duration, Instant};

#[derive(PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Hint {
    pub focus_id: String,
    pub window: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
}

// Only continuations may observe a changing edit marker. Excel can briefly
// keep its cell editor focused even after Enter has been queued.
#[cfg(any(windows, test))]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Transition {
    Initial,
    Continue,
    ExcelCommit,
}

#[cfg(any(windows, test))]
impl Transition {
    pub fn accepts_frame(
        self,
        expected: &crate::protocol::Window,
        actual: &crate::protocol::Window,
        foreground: bool,
    ) -> bool {
        if self == Self::ExcelCommit && !foreground {
            return false;
        }
        expected == actual
            || (foreground && self != Self::Initial && expected.edit_marker_changed(actual))
    }

    pub fn accepts_field(self, element: Option<&Value>, pid: u32) -> bool {
        self != Self::ExcelCommit
            || element.is_some_and(|e| {
                e["pid"] == pid
                    && e["role"] == "ControlType.DataItem"
                    && e["enabled"] == true
                    && e["password"] == false
            })
    }
}

// A click/key can return before the receiving thread has consumed it. Only
// repeat reads; a missing sample breaks stability. Lease errors are fatal.
pub fn settle<T>(
    live: impl FnMut() -> Result<()>,
    sample: impl FnMut() -> Option<T>,
    same: impl Fn(&T, &T) -> bool,
) -> Result<Option<T>> {
    settle_with_budget(false, live, sample, same)
}

pub fn settle_with_budget<T>(
    extended: bool,
    live: impl FnMut() -> Result<()>,
    sample: impl FnMut() -> Option<T>,
    same: impl Fn(&T, &T) -> bool,
) -> Result<Option<T>> {
    settle_timed(
        extended,
        live,
        sample,
        same,
        std::thread::sleep,
        Instant::now,
    )
}

fn settle_timed<T>(
    extended: bool,
    mut live: impl FnMut() -> Result<()>,
    mut sample: impl FnMut() -> Option<T>,
    same: impl Fn(&T, &T) -> bool,
    sleep: impl Fn(Duration),
    clock: impl Fn() -> Instant,
) -> Result<Option<T>> {
    let (attempts, budget) = if extended { (24, 800) } else { (8, 300) };
    let until = clock() + Duration::from_millis(budget);
    let mut last = None;
    for i in 0..attempts {
        let delay = if i == 0 { 40 } else { 30 };
        live()?;
        sleep(Duration::from_millis(delay));
        live()?;
        let now = sample();
        live()?;
        if let (Some(a), Some(b)) = (&last, &now)
            && same(a, b)
        {
            return Ok(now);
        }
        if clock() >= until {
            break;
        }
        last = now;
    }
    Ok(None)
}

pub fn after(
    action: &Action,
    result: &mut Value,
    observe: impl FnOnce() -> Result<Option<Hint>>,
) -> Result<()> {
    if matches!(
        action,
        Action::Input(Step::Click(_) | Step::Key { .. })
            | Action::Sequence { .. }
            | Action::Window {
                op: WindowOp::Activate
            }
            | Action::Browser(_)
            | Action::Uia { .. }
    ) {
        let hint = observe()?;
        result["focusAfter"] = serde_json::to_value(hint.filter(|h| {
            !h.focus_id.is_empty()
                && h.focus_id.encode_utf16().count() <= 512
                && !h.focus_id.chars().any(char::is_control)
        }))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::bail;

    // Exercise the production delay schedule without charging runner pauses
    // against the observation budget. Still check actual simulated elapsed time.
    fn simulate<T: PartialEq>(
        extended: bool,
        sample: impl FnMut() -> Option<T>,
        ms: u64,
    ) -> Option<T> {
        let start = Instant::now();
        let clock = std::cell::Cell::new(start);
        let result = settle_timed(
            extended,
            || Ok(()),
            sample,
            PartialEq::eq,
            |delay| clock.set(clock.get() + delay),
            || clock.get(),
        )
        .unwrap();
        assert_eq!(clock.get() - start, Duration::from_millis(ms));
        result
    }

    #[test]
    fn marker_changes_while_sampling_only_settle_on_the_original_foreground_frame() {
        use crate::protocol::Window;
        use Transition::*;
        let base: Window = serde_json::from_value(serde_json::json!({
            "id":"5", "pid":7, "title":"Scene", "x":1,"y":2,"width":800,"height":600
        }))
        .unwrap();
        let mut dirty = base.clone();
        dirty.title = "* Scene".into();
        assert!(!Initial.accepts_frame(&base, &dirty, true));
        assert!(!Continue.accepts_frame(&base, &dirty, false));
        assert!(!ExcelCommit.accepts_frame(&base, &base, false));
        let mut samples = [&base, &dirty, &dirty].into_iter();
        let result = simulate(
            false,
            || {
                samples
                    .next()
                    .filter(|w| Continue.accepts_frame(&base, w, true))
            },
            100,
        );
        assert!(result == Some(&dirty));
        assert_eq!(samples.len(), 0);
        let mut other = dirty.clone();
        other.title = "* * Scene".into();
        assert!(!Continue.accepts_frame(&base, &other, true));
        other = dirty.clone();
        other.id = "6".into();
        assert!(!Continue.accepts_frame(&base, &other, true));
        #[cfg(windows)]
        {
            other = dirty.clone();
            other.pid += 1;
            assert!(!Continue.accepts_frame(&base, &other, true));
            other = dirty.clone();
            other.owner = Some("12".into());
            assert!(!Continue.accepts_frame(&base, &other, true));
        }
    }

    #[test]
    fn excel_commit_skips_stale_editor_and_requires_two_safe_grid_observations() {
        let policy = Transition::ExcelCommit;
        let cell = serde_json::json!({"role":"ControlType.DataItem", "pid":7, "password":false, "enabled":true});
        let mut editor = cell.clone();
        editor["role"] = "ControlType.Pane".into();
        assert!(Transition::Continue.accepts_field(Some(&editor), 7));
        assert!(!policy.accepts_field(Some(&cell), 8));
        assert!(!policy.accepts_field(None, 7));
        for (key, value) in [("password", true), ("enabled", false)] {
            let mut unsafe_cell = cell.clone();
            unsafe_cell[key] = value.into();
            assert!(!policy.accepts_field(Some(&unsafe_cell), 7));
        }
        // A slow editor survives beyond the normal eight observations. A
        // missing observation after the first grid sample breaks the pair.
        let mut samples = std::iter::repeat_n(Some(&editor), 8).chain([
            Some(&cell),
            None,
            Some(&cell),
            Some(&cell),
        ]);
        let result = simulate(
            true,
            || {
                samples
                    .next()
                    .unwrap()
                    .filter(|e| policy.accepts_field(Some(e), 7))
            },
            370,
        );
        assert_eq!(result, Some(&cell));
        assert!(samples.next().is_none());
        assert!(
            settle_with_budget::<u8>(
                true,
                || bail!("lost foreground"),
                || panic!(),
                PartialEq::eq
            )
            .is_err()
        );
    }

    #[test]
    fn stale_and_interrupted_observations_never_become_the_next_pin() {
        let mut samples = [Some("old"), None, Some("old"), Some("new"), Some("new")].into_iter();
        let result = simulate(false, || samples.next().unwrap(), 160);
        assert_eq!(result, Some("new"));
        assert_eq!(samples.len(), 0);
        let mut unstable = (0..).map(Some);
        assert_eq!(simulate(false, || unstable.next().unwrap(), 250), None);
        assert!(settle::<u8>(|| bail!("revoked"), || panic!(), PartialEq::eq).is_err());
    }
}
