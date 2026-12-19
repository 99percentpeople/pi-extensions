//! Generic keyboard receiver guards and post-dispatch observations. The host
//! decides which checks to request. Never acquire focus or replay input here.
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

#[cfg(any(windows, test))]
pub use guarded::*;

#[cfg(any(windows, test))]
mod guarded {
    use crate::protocol::Window;
    use anyhow::{Result, ensure};
    use serde::Deserialize;

    // A provider's explicit writable/read-only state takes precedence over
    // its control type. Do not require a separate text-reading capability.
    pub fn text_receiver(role: &str, native: bool, writable: Option<bool>) -> bool {
        writable.unwrap_or(native || role == "ControlType.Edit")
    }

    #[derive(Clone, Deserialize, PartialEq, Eq)]
    #[serde(deny_unknown_fields)]
    pub struct TitleChange {
        prefix: String,
        suffix: String,
    }
    impl TitleChange {
        pub fn validate(&self) -> Result<()> {
            ensure!(
                !self.prefix.trim().is_empty()
                    && !self.suffix.trim().is_empty()
                    && self.prefix.len() <= 16
                    && self.suffix.encode_utf16().count() <= 240,
                "Invalid receiver title constraint"
            );
            Ok(())
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    pub enum Transition<'a> {
        Initial,
        Continue,
        Pinned(&'a TitleChange),
    }
    impl Transition<'_> {
        // This prefilter can never authorize dispatch by itself. A pinned
        // transition additionally requires both live UIA identities below.
        pub fn accepts_frame(self, expected: &Window, actual: &Window, foreground: bool) -> bool {
            if matches!(self, Self::Pinned(_)) && !foreground {
                return false;
            }
            if expected == actual {
                return true;
            }
            if self == Self::Initial || !foreground || !expected.same_frame(actual) {
                return false;
            }
            if let Self::Pinned(rule) = self
                && expected.title.ends_with(&rule.suffix)
                && actual
                    .title
                    .strip_prefix(&rule.prefix)
                    .and_then(|s| s.strip_suffix(&rule.suffix))
                    .is_some_and(|name| !name.trim().is_empty())
            {
                return true;
            }
            expected.edit_marker_changed(actual)
        }
    }

    pub struct DocumentPin {
        pub rule: TitleChange,
        focus_id: String,
        tab_id: String,
    }
    impl DocumentPin {
        // Only seed an edit or verify an actual change. Ordinary keystrokes
        // never walk the tab tree. A focus move invalidates a pending exception.
        pub fn advance(
            pending: &mut Option<Self>,
            guard: &mut Window,
            actual: &Window,
            focus_id: &str,
            next: Option<&TitleChange>,
            tab: impl FnOnce() -> Result<Option<String>>,
        ) -> Result<()> {
            if let Some(pin) = pending {
                if guard != actual {
                    ensure!(
                        Transition::Pinned(&pin.rule).accepts_frame(guard, actual, true)
                            && pin.focus_id == focus_id
                            && tab()?.as_ref() == Some(&pin.tab_id),
                        "Selected tab or editor changed. Observe again."
                    );
                    guard.clone_from(actual);
                    if let Some(rule) = next {
                        pin.rule = rule.clone();
                    } else {
                        *pending = None;
                    }
                    return Ok(());
                }
                if pin.focus_id == focus_id {
                    if let Some(rule) = next {
                        pin.rule = rule.clone();
                    }
                    return Ok(());
                }
                *pending = None;
            }
            if let Some(rule) = next
                && guard.same_frame(actual)
                && let Some(tab_id) = tab()?
            {
                *pending = Some(Self {
                    rule: rule.clone(),
                    focus_id: focus_id.into(),
                    tab_id,
                });
            }
            Ok(())
        }
    }
}

// A click/key can return before the receiving thread has consumed it. Only
// repeat reads; a missing sample breaks stability. Lease errors are fatal.
pub fn settle<T>(
    live: impl FnMut() -> Result<()>,
    sample: impl FnMut() -> Option<T>,
    same: impl Fn(&T, &T) -> bool,
) -> Result<Option<T>> {
    settle_timed(live, sample, same, std::thread::sleep, Instant::now)
}

fn settle_timed<T>(
    mut live: impl FnMut() -> Result<()>,
    mut sample: impl FnMut() -> Option<T>,
    same: impl Fn(&T, &T) -> bool,
    mut sleep: impl FnMut(Duration),
    clock: impl Fn() -> Instant,
) -> Result<Option<T>> {
    let until = clock() + Duration::from_millis(300);
    let mut last = None;
    for i in 0..8 {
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
    use crate::protocol::Window;
    use anyhow::bail;
    use serde_json::json;

    fn simulate<T: PartialEq>(sample: impl FnMut() -> Option<T>, ms: u64) -> Option<T> {
        let start = Instant::now();
        let clock = std::cell::Cell::new(start);
        let result = settle_timed(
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
    fn frame(title: &str) -> Window {
        serde_json::from_value(
            json!({"id":"5", "pid":7, "title":title, "x":1,"y":2,"width":800,"height":600}),
        )
        .unwrap()
    }

    #[test]
    fn marker_changes_while_sampling_only_settle_on_the_original_foreground_frame() {
        use Transition::*;
        let base = frame("Scene");
        let dirty = frame("* Scene");
        assert!(!Initial.accepts_frame(&base, &dirty, true));
        assert!(!Continue.accepts_frame(&base, &dirty, false));
        let mut samples = [&base, &dirty, &dirty].into_iter();
        let result = simulate(
            || {
                samples
                    .next()
                    .filter(|w| Continue.accepts_frame(&base, w, true))
            },
            100,
        );
        assert!(result == Some(&dirty));
        assert_eq!(samples.len(), 0);
        assert!(!Continue.accepts_frame(&base, &frame("* * Scene"), true));
        let mut other = dirty.clone();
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
    fn title_constraint_is_one_shot_and_requires_both_live_identities() {
        let base = frame("First - Editor");
        let edited = frame("*新标题 😀 - Editor");
        let rule: TitleChange =
            serde_json::from_value(json!({"prefix":"*","suffix":" - Editor"})).unwrap();
        rule.validate().unwrap();
        let mut guard = base.clone();
        let mut pin = None;
        let live = || Ok(Some("tab".to_string()));
        DocumentPin::advance(&mut pin, &mut guard, &base, "editor", Some(&rule), live).unwrap();
        assert!(pin.is_some());
        for policy in [Transition::Initial, Transition::Continue] {
            assert!(!policy.accepts_frame(&base, &edited, true));
        }
        assert!(!Transition::Pinned(&rule).accepts_frame(&base, &edited, false));
        for title in [
            "Saved - Editor",
            "*Changed - Other",
            "*Missing suffix",
            "* - Editor",
        ] {
            assert!(!Transition::Pinned(&rule).accepts_frame(&base, &frame(title), true));
        }
        let mut other = edited.clone();
        other.bounds.x += 1;
        assert!(DocumentPin::advance(&mut pin, &mut guard, &other, "editor", None, live).is_err());
        other = edited.clone();
        other.id = "8".into();
        assert!(DocumentPin::advance(&mut pin, &mut guard, &other, "editor", None, live).is_err());
        for (focus, tab) in [
            ("editor", None),
            ("other", Some("tab")),
            ("editor", Some("different")),
        ] {
            assert!(
                DocumentPin::advance(&mut pin, &mut guard, &edited, focus, None, || Ok(
                    tab.map(String::from)
                ))
                .is_err()
            );
        }
        DocumentPin::advance(&mut pin, &mut guard, &base, "editor", None, || {
            panic!("redundant tab scan")
        })
        .unwrap();
        DocumentPin::advance(&mut pin, &mut guard, &edited, "editor", None, live).unwrap();
        assert!(pin.is_none() && guard == edited);
        assert!(!Transition::Continue.accepts_frame(&guard, &frame("*Second - Editor"), true));
        DocumentPin::advance(&mut pin, &mut guard, &edited, "editor", Some(&rule), live).unwrap();
        DocumentPin::advance(&mut pin, &mut guard, &edited, "other", None, || {
            panic!("redundant tab scan")
        })
        .unwrap();
        assert!(pin.is_none());
    }

    #[test]
    fn literal_text_needs_a_field_not_just_keyboard_focus() {
        for role in [
            "ControlType.Window",
            "ControlType.DataItem",
            "ControlType.Pane",
            "ControlType.Document",
        ] {
            assert!(!text_receiver(role, false, None));
            assert!(text_receiver(role, false, Some(true)));
            assert!(!text_receiver(role, true, Some(false)));
        }
        assert!(!text_receiver("ControlType.Edit", true, Some(false)));
        assert!(text_receiver("ControlType.Edit", false, None));
        assert!(text_receiver("ControlType.Document", true, None));
        assert!(text_receiver("ControlType.Custom", false, Some(true)));
    }

    #[test]
    fn invalid_constraints_do_not_authorize_title_changes() {
        for bad in [
            json!({"ignoreTitle":true}),
            json!({"prefix":"", "suffix":" - Editor"}),
            json!({"prefix":"*", "suffix":" "}),
        ] {
            if let Ok(rule) = serde_json::from_value::<TitleChange>(bad) {
                assert!(rule.validate().is_err());
            }
        }
    }

    #[test]
    fn stale_and_interrupted_observations_never_become_the_next_pin() {
        let mut samples = [Some("old"), None, Some("old"), Some("new"), Some("new")].into_iter();
        assert_eq!(simulate(|| samples.next().unwrap(), 160), Some("new"));
        let mut unstable = (0..).map(Some);
        assert_eq!(simulate(|| unstable.next().unwrap(), 250), None);
        assert!(settle::<u8>(|| bail!("revoked"), || panic!(), PartialEq::eq).is_err());
    }
}
