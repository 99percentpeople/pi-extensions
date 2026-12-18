use super::{
    Desktop, Point, check_window, command, cursor, cursor_json, editor, focus, layout,
    lease::timestamp,
};
use crate::{
    plan::validate,
    protocol::{Button, Pointer, Request, Step, Window},
    receiver::Transition,
    windows_keys::{Keys, guarded_typing, key, mapped_scans, scan_candidate, send_command},
};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    sync::atomic::Ordering::SeqCst,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::POINT,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

fn absolute(value: i16, origin: i32, size: i32) -> Result<i32> {
    ensure!(
        (1..=65536).contains(&size) && (0..size).contains(&(i32::from(value) - origin)),
        "Invalid virtual screen coordinate"
    );
    Ok((((i64::from(value) - i64::from(origin)) * 65536 + 32768) / i64::from(size)) as i32)
}
fn mouse(flags: u32, data: i32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dwFlags: flags,
                mouseData: data as u32,
                ..Default::default()
            },
        },
    }
}
fn motion_event(stroke: bool) -> INPUT {
    mouse(
        MOUSEEVENTF_MOVE
            | MOUSEEVENTF_ABSOLUTE
            | MOUSEEVENTF_VIRTUALDESK
            | if stroke {
                MOUSEEVENTF_MOVE_NOCOALESCE
            } else {
                0
            },
        0,
    )
}
fn motion((x, y): Point, stroke: bool) -> Result<INPUT> {
    let mut event = motion_event(stroke);
    unsafe {
        event.Anonymous.mi.dx = absolute(
            x,
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
        )?;
        event.Anonymous.mi.dy = absolute(
            y,
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )?;
    }
    Ok(event)
}
fn dispatch(events: &[INPUT]) -> usize {
    // INPUT is the SDK's aligned mouse/keyboard union. SendInput synchronously
    // copies the complete slice, returning the number actually inserted.
    unsafe {
        SendInput(
            events.len() as u32,
            events.as_ptr(),
            size_of::<INPUT>() as i32,
        ) as usize
    }
}
fn send(events: &[INPUT]) -> Result<()> {
    ensure!(
        dispatch(events) == events.len(),
        "System input incomplete. Observe before retrying."
    );
    Ok(())
}
fn check_modifiers() -> Result<()> {
    for vk in [VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN] {
        ensure!(
            unsafe { GetAsyncKeyState(vk.into()) } >= 0,
            "Release held modifiers before input"
        );
    }
    Ok(())
}
fn blender_scans(target: &focus::Focus, keys: &[u16]) -> Option<Vec<u16>> {
    if !scan_candidate(keys) || !command::blender_surface(target) {
        return None;
    }
    let thread = unsafe { GetWindowThreadProcessId(target.handles.1, std::ptr::null_mut()) };
    if thread == 0 {
        return None;
    }
    let layout = unsafe { GetKeyboardLayout(thread) };
    if layout.is_null() {
        return None;
    }
    mapped_scans(keys, |vk| {
        let scan = unsafe { MapVirtualKeyExW(vk.into(), MAPVK_VK_TO_VSC_EX, layout) };
        // The non-EX reverse map returns generic modifiers (VK_SHIFT etc.).
        let back = unsafe { MapVirtualKeyExW(scan, MAPVK_VSC_TO_VK, layout) };
        (back == u32::from(vk)).then_some(scan.try_into().ok()?)
    })
}
fn validate_chord(keys: &[u16]) -> Result<()> {
    let Some((&vk, mods)) = keys.split_last() else {
        bail!("Empty chord")
    };
    ensure!(
        matches!(vk, 8 | 9 | 13 | 27 | 32..=40 | 46 | 48..=57 | 65..=90 | 112..=123 | 187..=191 | 219 | 221)
            && mods.len() <= 4
            && mods.iter().enumerate().all(|(i, m)| matches!(
                *m,
                VK_SHIFT | VK_CONTROL | VK_MENU | VK_LWIN
            ) && !mods[..i].contains(m)),
        "Invalid Windows chord"
    );
    Ok(())
}
impl Desktop {
    pub(super) fn check_keyboard(&self, target: &focus::Focus) -> Result<()> {
        self.live()?;
        check_modifiers()?;
        ensure!(
            focus::handles()? == target.handles,
            "Focus changed. Run focus again."
        );
        Ok(())
    }
    pub(super) fn keyboard(&self, target: &focus::Focus, keys: Keys<'_>) -> Result<()> {
        self.check_keyboard(target)?;
        keys.send(dispatch)
    }
    fn type_keys(&self, target: &focus::Focus, text: &str, delay: u16) -> Result<()> {
        ensure!(
            !command::blender_surface(target),
            "Blender exposes only the window, not a verified text field. No text sent. Check the search box visually and inspect focus.imeMode. Prefer menus if an IME may convert letters. Verify any ASCII key steps before submitting."
        );
        let packets = guarded_typing(text, delay, || command::excel_cell(target))?;
        let mut checked = Instant::now();
        let mut after_enter = false;
        let mut sent = 0;
        let progress = |e: anyhow::Error, n: usize| {
            if n == 0 {
                e
            } else {
                anyhow::anyhow!(
                    "{e} Already sent {n} characters to the input queue. Inspect the field; do not replay."
                )
            }
        };
        for (i, (keys, pause)) in packets.enumerate() {
            let enter = matches!(keys, Keys::Chord([VK_RETURN]));
            if i > 0 && (enter || after_enter || checked.elapsed() >= Duration::from_millis(80)) {
                let current = focus::read().map_err(|e| progress(e, sent))?;
                if current.focus_id != target.focus_id || current.protected() {
                    return Err(progress(
                        anyhow::anyhow!("Focus changed or protected field."),
                        sent,
                    ));
                }
                checked = Instant::now();
            }
            let count = match keys {
                Keys::Text(s) => s.chars().count(),
                Keys::Chord(_) => 1,
            };
            self.keyboard(target, keys).map_err(|e| progress(e, sent))?;
            sent += count;
            // Start the gap *after* insertion so focus checks can't consume it.
            if pause > 0 {
                self.wait(pause).map_err(|e| progress(e, sent))?;
            }
            after_enter = enter;
        }
        Ok(())
    }
    pub(super) fn input(&self, req: &Request) -> Result<Value> {
        let (steps, sequence) = req.input_steps()?;
        validate(steps, &req.monitors, sequence, |c| {
            validate_chord(&c.windows)
        })?;
        if !req.monitors.is_empty() {
            layout(&req.monitors)?;
        }
        let modified = steps.iter().any(|s| {
            matches!(s,
                Step::Click(p) | Step::Mousedown(p) | Step::Scroll(p) if !p.modifiers.is_empty()
            )
        });
        ensure!(
            self.lease.is_some() || !modified,
            "Windows pointer modifiers require the control indicator"
        );
        let targets = req.targets(|w| check_window(Some(w)))?;
        let mut input = Input {
            desktop: self,
            req,
            guard: targets.default.cloned(),
            queued_input: false,
            excel_commit: false,
            handoff: None,
            up: 0,
            mods: 0,
        };
        let mut previous = None;
        for (i, step) in steps.iter().enumerate() {
            let activate = targets.may_activate(steps, i);
            let mut transition = Transition::Initial;
            if !matches!(step, Step::Wait { .. }) {
                let expected = targets.at(i);
                input.guard = expected.cloned();
                let committed = std::mem::take(&mut input.excel_commit);
                if let Some(w) = expected
                    && previous == Some(w)
                {
                    if matches!(
                        step,
                        Step::Key { .. } | Step::Type { .. } | Step::Paste { .. }
                    ) {
                        // Never relax initial activation. A continuation samples
                        // against the original guard throughout focus settling.
                        if !activate {
                            transition = if committed {
                                Transition::ExcelCommit
                            } else {
                                Transition::Continue
                            };
                        }
                    } else if let Some(active) = super::describe(unsafe { GetForegroundWindow() })
                        && w.edit_marker_changed(&active)
                    {
                        input.guard = Some(active);
                    }
                }
                previous = expected;
            }
            if let Err(error) = input.step(step, activate, transition) {
                input.release()?;
                if sequence {
                    bail!("Step {}: {error}", i + 1);
                }
                return Err(error);
            }
        }
        if !sequence && matches!(steps[0], Step::Type { .. }) {
            let method = if input.queued_input {
                "sendInput"
            } else {
                "replaceSelection"
            };
            let mut result = json!({"sent":true,"typeMethod":method});
            if let Some(f) = input.handoff {
                result["handoff"] = json!({"window": f.window.id, "focusId": f.focus_id});
            }
            return Ok(result);
        }
        if !sequence && matches!(steps[0], Step::Key { .. }) {
            return Ok(json!({"sent":true}));
        }
        Ok(json!({"cursor":cursor_json()?,"completed":steps.len()}))
    }
}

const MODS: [u16; 3] = [VK_SHIFT, VK_CONTROL, VK_MENU];
pub(super) fn emergency_release(up: u32, mods: u32) -> Result<()> {
    let mut failed = false;
    if matches!(
        up,
        MOUSEEVENTF_LEFTUP | MOUSEEVENTF_RIGHTUP | MOUSEEVENTF_MIDDLEUP
    ) {
        failed = send(&[mouse(up, 0)]).is_err();
    }
    for (i, vk) in MODS.iter().enumerate().rev() {
        if mods & (1 << i) != 0 {
            failed |= send(&[key(*vk, 0, true)]).is_err();
        }
    }
    ensure!(
        !failed,
        "Cannot confirm Windows input release. Check the desktop."
    );
    Ok(())
}
struct Input<'a> {
    desktop: &'a Desktop,
    req: &'a Request,
    guard: Option<Window>,
    // A synchronous edit can overtake earlier queued input (e.g. Ctrl+A).
    // Keep the rest of such a sequence in the same input queue.
    queued_input: bool,
    excel_commit: bool,
    handoff: Option<focus::Focus>,
    up: u32,
    mods: u32,
}
impl Input<'_> {
    fn pending(&mut self, up: u32) {
        self.up = up;
        if let Some(state) = &self.desktop.lease {
            state.release.store(up, SeqCst);
        }
    }
    fn release(&mut self) -> Result<()> {
        // Releases are allowed after the lease is revoked. Leave any unconfirmed
        // release visible to the independent indicator's emergency cleanup.
        let mouse = emergency_release(self.up, 0);
        if mouse.is_ok() {
            self.pending(0);
        }
        let keys = emergency_release(0, self.mods);
        if keys.is_ok() {
            self.mods = 0;
            if let Some(state) = &self.desktop.lease {
                state.modifiers.store(0, SeqCst);
            }
        }
        mouse.and(keys)
    }
    fn target(&self, point: Point) -> Result<()> {
        self.desktop.live()?;
        ensure!(cursor()? == point, "System pointer could not reach target");
        if let Some(guard) = &self.guard {
            check_window(Some(guard))?;
            let p = POINT {
                x: point.0.into(),
                y: point.1.into(),
            };
            super::check_point(guard, p)?;
        }
        Ok(())
    }
    fn approach(&self, p: &Pointer) -> Result<Point> {
        let from = cursor()?;
        let (Some(x), Some(y)) = (p.x, p.y) else {
            return Ok(from);
        };
        if let Some(path) = &p.motion {
            path.play(from, (x, y), &self.req.monitors, |at, point| {
                self.desktop.until(at)?;
                if let Some(point) = point {
                    send(&[motion(point, true)?])?;
                }
                Ok(())
            })?;
        } else if self.up == 0
            && let Some(state) = &self.desktop.lease
        {
            state.x.store(x.into(), SeqCst);
            state.y.store(y.into(), SeqCst);
            state.stamp.store(timestamp(), SeqCst);
        }
        self.desktop.live()?;
        send(&[motion((x, y), true)?])?;
        Ok((x, y))
    }
    fn step(&mut self, step: &Step, auto_activate: bool, transition: Transition) -> Result<()> {
        self.desktop.live()?;
        let p = match step {
            Step::Wait { ms } => return self.desktop.wait(*ms),
            Step::Mouseup { .. } => {
                self.desktop.wait(20)?;
                return self.release();
            }
            Step::Key { focus_id, .. }
            | Step::Type { focus_id, .. }
            | Step::Paste { focus_id, .. } => {
                let target =
                    self.desktop
                        .keyboard_target(self.guard.as_ref(), auto_activate, transition)?;
                ensure!(
                    focus_id.as_ref().is_none_or(|id| *id == target.focus_id),
                    "Focus changed. The supplied focusId no longer matches. Check the latest focusWindow and focusId or run focus again."
                );
                return match step {
                    Step::Paste { text, .. } => {
                        self.queued_input = true;
                        super::clipboard::run(
                            self.desktop,
                            &crate::protocol::ClipboardOp::Paste {
                                text: text.clone(),
                                focus_id: target.focus_id,
                            },
                        )
                        .map(drop)
                    }
                    Step::Key { chord, .. } => {
                        self.queued_input = true;
                        let keys = &chord.windows;
                        let commit = self.guard.is_some()
                            && keys == &[VK_RETURN]
                            && command::excel_editor(&target);
                        let scans = blender_scans(&target, keys);
                        self.desktop.check_keyboard(&target)?;
                        let tag = self
                            .desktop
                            .lease
                            .as_ref()
                            .map_or(0, |lease| lease.escape_tag);
                        Keys::Chord(keys).send_with_options(scans.as_deref(), tag, dispatch)?;
                        self.excel_commit = commit;
                        Ok(())
                    }
                    Step::Type {
                        text,
                        type_delay_ms,
                        ..
                    } => {
                        ensure!(
                            !target.protected(),
                            "Cannot type into a protected field or a field with unknown protection state"
                        );
                        let delay = type_delay_ms.unwrap_or(0);
                        if !self.req.keyboard_only
                            && !self.queued_input
                            && delay == 0
                            && editor::insert(self.desktop, &target, text, false)?
                        {
                            return Ok(());
                        }
                        self.queued_input = true;
                        // A supplied focusId is always strict. Standalone requests
                        // also carry a host-generated initial pin after preparation.
                        let unpinned = match &self.req.action {
                            crate::protocol::Action::Sequence { .. } => focus_id.is_none(),
                            _ => self.req.command_handoff,
                        };
                        if unpinned
                            && !text.contains('\n')
                            && let Some(frame) = &self.guard
                            && command::starts_on_canvas(&target, frame)
                        {
                            let canvas = target.handles.1;
                            self.handoff = send_command(
                                target,
                                text,
                                delay,
                                |prior| command::observe(self.desktop, frame, canvas, prior),
                                |current, keys| self.desktop.keyboard(current, keys),
                                |ms| self.desktop.wait(ms),
                            )?;
                            return Ok(());
                        }
                        self.desktop.type_keys(&target, text, delay)
                    }
                    _ => unreachable!(),
                };
            }
            Step::Click(p) | Step::Move(p) | Step::Scroll(p) | Step::Mousedown(p) => p,
        };
        self.queued_input = true;
        let point = self.approach(p)?;
        if self.up != 0 {
            return Ok(());
        }
        self.target(point)?;
        if matches!(step, Step::Move(_)) {
            return Ok(());
        }
        if !p.modifiers.is_empty() {
            check_modifiers()?;
            let state = self.desktop.lease.as_ref().unwrap();
            for (i, name) in ["shift", "ctrl", "alt"].iter().enumerate() {
                if p.modifiers.iter().any(|m| m == name) {
                    self.mods |= 1 << i;
                    state.modifiers.store(self.mods, SeqCst);
                    self.desktop.live()?;
                    send(&[key(MODS[i], 0, false)])?;
                }
            }
            self.target(point)?;
        }
        if matches!(step, Step::Scroll(_)) {
            self.desktop.live()?;
            send(&[
                motion(point, false)?,
                mouse(MOUSEEVENTF_WHEEL, -120 * i32::from(p.delta.unwrap())),
            ])?;
            return self.release();
        }
        let (down, up) = match p.button {
            Button::Left => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
            Button::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
            Button::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
        };
        for index in 0..p.count {
            if index > 0 {
                self.desktop.wait(85)?;
                send(&[motion(point, true)?])?;
                self.target(point)?;
            }
            // Record the emergency release before dispatch, not after. Pair
            // the final absolute move with the press in one SendInput call.
            let events = [motion(point, false)?, mouse(down, 0), mouse(up, 0)];
            self.pending(up);
            self.desktop.live()?;
            let drag = matches!(step, Step::Mousedown(_));
            let len = if !drag && p.hold_ms == Some(0) { 3 } else { 2 };
            let sent = dispatch(&events[..len]);
            if sent != 2 {
                self.pending(0);
            }
            ensure!(
                sent == len,
                "System mouse input incomplete. Observe before retrying."
            );
            if drag {
                return self.desktop.wait(25);
            }
            if len == 2 {
                self.desktop.wait(p.hold_ms.unwrap_or(20))?;
                send(&events[2..])?;
                self.pending(0);
            }
        }
        self.release()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pixel_centres_and_chord_limits() {
        // Movement and straight strokes are non-coalescing and never press a button.
        assert_eq!(unsafe { motion_event(true).Anonymous.mi.dwFlags }, 0xe001);
        assert_eq!(unsafe { motion_event(false).Anonymous.mi.dwFlags }, 0xc001);
        for x in -1920..1920 {
            assert_eq!(
                (absolute(x, -1920, 3840).unwrap() * 3840) >> 16,
                i32::from(x) + 1920
            );
        }
        assert!(absolute(1920, -1920, 3840).is_err());
        assert!(validate_chord(&[17, 16, 65]).is_ok());
        for bad in [&[17, 17, 65][..], &[1], &[18], &[65, 66], &[]] {
            assert!(validate_chord(bad).is_err());
        }
        assert_eq!(
            unsafe { key(0, 0xD800, true).Anonymous.ki.dwFlags },
            KEYEVENTF_UNICODE | KEYEVENTF_KEYUP
        );
    }
}
