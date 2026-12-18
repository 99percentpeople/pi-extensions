//! WinEvent and UIA callbacks only wake the worker. Re-read the guarded
//! state after input, and periodically reconcile missing notifications.
use super::{Desktop, Window, describe, focus, uia::Watch, windows};
use crate::controls::Selector;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    cell::Cell,
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{HWND, WAIT_FAILED},
    UI::{Accessibility::*, WindowsAndMessaging::*},
};

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
enum Condition {
    Window,
    WindowGone,
    FocusChanged,
    ForegroundChanged,
    ControlAppeared,
    ControlGone,
    ControlState,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EventWait {
    condition: Condition,
    window: Option<String>,
    title: Option<String>,
    focus_id: Option<String>,
    control: Option<Selector>,
    timeout_ms: u32,
    interval_ms: u32,
}
impl EventWait {
    fn validate(&self) -> Result<()> {
        ensure!(
            (50..=30000).contains(&self.timeout_ms) && (50..=5000).contains(&self.interval_ms),
            "Invalid event deadline"
        );
        let control = matches!(
            self.condition,
            Condition::ControlAppeared | Condition::ControlGone | Condition::ControlState
        );
        ensure!(
            control == self.control.is_some(),
            "Missing or unexpected UIA control selector"
        );
        if let Some(filter) = &self.control {
            ensure!(
                self.title.is_none()
                    && self.focus_id.is_none()
                    && self.window.as_ref().is_some_and(|w| w
                        .parse::<isize>()
                        .is_ok_and(|n| n > 0 && n.to_string() == *w)),
                "Control waits require a Windows window ID"
            );
            filter.validate(self.condition == Condition::ControlState)?;
        }
        Ok(())
    }
    fn matches(&self, w: &Window) -> bool {
        self.window.as_ref().is_none_or(|id| *id == w.id)
            && self
                .title
                .as_ref()
                .is_none_or(|s| w.title.to_lowercase().contains(&s.to_lowercase()))
    }
    fn matching(&self) -> Result<Vec<Window>> {
        let mut all = windows()?;
        ensure!(
            all.len() < 150,
            "Window list truncated; cannot verify event"
        );
        all.retain(|w| self.matches(w));
        Ok(all)
    }
}
thread_local! {static SIGNALS: Cell<u32> = const {Cell::new(0)};}
unsafe extern "system" fn notify(
    _: HWINEVENTHOOK,
    _: u32,
    _: HWND,
    _: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    SIGNALS.set(SIGNALS.get().saturating_add(1));
}
// Limit each drain so a flood of events cannot starve lease or Esc checks.
pub(super) fn pump() -> Result<()> {
    let mut msg = MSG::default();
    for _ in 0..64 {
        unsafe {
            if PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) == 0 {
                break;
            }
            ensure!(msg.message != WM_QUIT, "Desktop helper stopped");
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}
pub(super) struct Listener<'a> {
    spec: &'a EventWait,
    hooks: Vec<HWINEVENTHOOK>,
    prior: Vec<String>,
    control: Option<Watch>,
}
impl Drop for Listener<'_> {
    fn drop(&mut self) {
        for hook in self.hooks.drain(..) {
            unsafe {
                UnhookWinEvent(hook);
            }
        }
    }
}
impl<'a> Listener<'a> {
    pub fn subscribe(d: &Desktop, spec: &'a EventWait, before_input: bool) -> Result<Self> {
        spec.validate()?;
        let mut listener = Self {
            spec,
            hooks: vec![],
            prior: vec![],
            control: None,
        };
        if let Some(filter) = &spec.control {
            let watch = Watch::subscribe(spec.window.as_deref().context("Missing UIA window")?)?;
            // Both subscriptions precede the baseline and the first input step.
            if before_input {
                let (matched, _, _) =
                    watch.sample(d, filter, spec.condition == Condition::ControlGone)?;
                ensure!(
                    !matched,
                    "UIA condition already met before input. Inspect again."
                );
            }
            listener.control = Some(watch);
            return Ok(listener);
        }
        pump()?;
        SIGNALS.set(0);
        for (first, last) in [
            (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
            (EVENT_OBJECT_CREATE, EVENT_OBJECT_HIDE),
            (EVENT_OBJECT_FOCUS, EVENT_OBJECT_FOCUS),
            (EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_NAMECHANGE),
        ] {
            let hook = unsafe {
                SetWinEventHook(
                    first,
                    last,
                    null_mut(),
                    Some(notify),
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                )
            };
            ensure!(
                !hook.is_null(),
                "Cannot subscribe to Windows desktop events"
            );
            listener.hooks.push(hook);
        }
        if before_input {
            match spec.condition {
                Condition::Window => {
                    listener.prior = spec.matching()?.into_iter().map(|w| w.id).collect()
                }
                Condition::WindowGone => ensure!(
                    !spec.matching()?.is_empty(),
                    "No matching window to close before input"
                ),
                Condition::FocusChanged => listener.prior.push(focus::read()?.focus_id),
                Condition::ForegroundChanged => listener
                    .prior
                    .push((unsafe { GetForegroundWindow() } as isize).to_string()),
                _ => anyhow::bail!("Missing UIA control selector"),
            }
        } else if let Some(id) = &spec.focus_id {
            listener.prior.push(id.clone());
        }
        Ok(listener)
    }
    pub fn wait(self, d: &Desktop) -> Result<Value> {
        let start = Instant::now();
        let deadline = start + Duration::from_millis(self.spec.timeout_ms.into());
        let mut samples = 0u32;
        let mut wakes = 0u32;
        loop {
            d.live()?;
            pump()?;
            samples += 1;
            let count = SIGNALS.get();
            let mut focus_id = None;
            let mut control = None;
            let (matched, window) = match self.spec.condition {
                Condition::ControlAppeared | Condition::ControlGone | Condition::ControlState => {
                    let watch = self.control.as_ref().context("Missing UIA subscription")?;
                    let filter = self.spec.control.as_ref().context("Missing UIA selector")?;
                    let (matched, w, item) =
                        watch.sample(d, filter, self.spec.condition == Condition::ControlGone)?;
                    control = Some(item);
                    (matched, Some(w))
                }
                Condition::Window | Condition::WindowGone => {
                    let w = self
                        .spec
                        .matching()?
                        .into_iter()
                        .find(|w| !self.prior.contains(&w.id));
                    (w.is_some() == (self.spec.condition == Condition::Window), w)
                }
                Condition::ForegroundChanged => {
                    let w = describe(unsafe { GetForegroundWindow() });
                    (
                        w.as_ref()
                            .is_some_and(|w| self.spec.matches(w) && !self.prior.contains(&w.id)),
                        w,
                    )
                }
                Condition::FocusChanged => match focus::read() {
                    Ok(f) => {
                        let changed = !self.prior.contains(&f.focus_id);
                        focus_id = Some(f.focus_id);
                        (changed, Some(f.window))
                    }
                    Err(_) => (false, None), // transitional foreground, no stable focus yet
                },
            };
            if matched || Instant::now() >= deadline {
                d.live()?;
                let mut result = json!({
                    "condition": self.spec.condition, "samples": samples,
                    "matched": matched, "timedOut": !matched, "window": window,
                    "waitedMs": start.elapsed().as_millis()
                });
                if let Some(item) = control {
                    result["source"] = json!("uia");
                    result["signals"] = json!(wakes);
                    result["control"] = item;
                } else {
                    result["source"] = json!("winEvent");
                    result["signals"] = json!(SIGNALS.get());
                    result["focusId"] = json!(focus_id);
                }
                return Ok(result);
            }
            let next =
                deadline.min(Instant::now() + Duration::from_millis(self.spec.interval_ms.into()));
            while Instant::now() < next && SIGNALS.get() == count {
                d.live()?;
                let ms = next
                    .saturating_duration_since(Instant::now())
                    .as_millis()
                    .clamp(1, 20) as u32;
                if let Some(watch) = &self.control {
                    if watch.wait(Duration::from_millis(ms.into()))? {
                        wakes += 1;
                        break;
                    }
                    continue;
                }
                ensure!(
                    unsafe {
                        MsgWaitForMultipleObjectsEx(0, null(), ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
                    } != WAIT_FAILED,
                    "Desktop event wait failed"
                );
                pump()?;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_control_wait_cannot_turn_into_unconditional_input() {
        let valid = json!({"condition":"controlGone","window":"42","control":{"name":"Fixture"},
            "timeoutMs":500,"intervalMs":1000});
        let parse = |spec| {
            serde_json::from_value::<EventWait>(spec)
                .unwrap()
                .validate()
        };
        parse(valid.clone()).unwrap();
        for (key, bad) in [
            ("condition", json!("windowGone")),
            ("condition", json!("controlState")),
            ("control", Value::Null),
            ("window", Value::Null),
            ("window", json!("0")),
            ("title", json!("Fixture")),
            ("control", json!({"name":"Fixture","selected":false})),
        ] {
            let mut invalid = valid.clone();
            invalid[key] = bad;
            assert!(parse(invalid).is_err());
        }
    }
}
