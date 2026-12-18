use super::{Desktop, window_id};
use crate::plan::{Targets, validate};
use crate::protocol::{Button, Pointer, Rect, Step, Window};
use anyhow::{Context, Result, bail, ensure};
use rustix::time::{ClockId, clock_gettime};
use serde_json::{Value, json};
use std::{
    fs, thread,
    time::{Duration, Instant},
};
use x11rb::protocol::{xproto as x, xtest};

#[path = "keyboard.rs"]
mod keyboard;

const fn number(button: Button) -> u8 {
    match button {
        Button::Left => 1,
        Button::Middle => 2,
        Button::Right => 3,
    }
}

struct Input<'a> {
    desktop: &'a Desktop<'a>,
    guard: Option<&'a Window>,
    monitors: &'a [Rect],
    button: Option<u8>,
    keys: Vec<u8>,
}

impl Desktop<'_> {
    fn begin_input<'a>(
        &'a self,
        guard: Option<&'a Window>,
        monitors: &'a [Rect],
    ) -> Result<Input<'a>> {
        xtest::get_version(&self.conn, 2, 2)?
            .reply()
            .context("XTEST unavailable")?;
        Ok(Input {
            desktop: self,
            guard,
            monitors,
            button: None,
            keys: vec![],
        })
    }

    // Check the selection immediately before the shortcut, *after* the
    // potentially slow AT-SPI focus lookup. Never dispatch a nested plan.
    pub(super) fn clipboard_shortcut(
        &self,
        w: &Window,
        id: String,
        copy: bool,
        ready: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        self.check_window(Some(w))?;
        let mut input = self.begin_input(Some(w), &[])?;
        let step = Step::Key {
            chord: crate::protocol::Chord {
                x11: if copy { "ctrl+c" } else { "ctrl+v" }.into(),
            },
            focus_id: Some(id),
        };
        input.keyboard(&step, ready)
    }

    pub(super) fn input(
        &self,
        steps: &[Step],
        targets: Targets<'_>,
        monitors: &[Rect],
        sequence: bool,
    ) -> Result<Value> {
        validate(steps, monitors, sequence, |c| {
            keyboard::chord(&c.x11).map(drop)
        })?;
        let mut input = self.begin_input(targets.default, monitors)?;
        for (i, step) in steps.iter().enumerate() {
            input.guard = targets.at(i);
            if let Err(err) = input.step(step, targets.may_activate(steps, i)) {
                input.release()?;
                if sequence {
                    bail!("Step {}: {err}", i + 1);
                }
                return Err(err);
            }
        }
        if !sequence && matches!(steps[0], Step::Type { .. } | Step::Key { .. }) {
            return Ok(json!({"sent":true,"typeMethod":"keyboard"}));
        }
        let (x, y) = self.cursor()?;
        Ok(json!({"cursor":{"x":x,"y":y}, "completed":steps.len()}))
    }
}

impl Input<'_> {
    fn send(&self, kind: u8, detail: u8, x: i16, y: i16) -> Result<()> {
        let d = self.desktop;
        // Releases must still run after lease expiry, Esc, SIGHUP or SIGTERM.
        if !matches!(kind, x::BUTTON_RELEASE_EVENT | x::KEY_RELEASE_EVENT) {
            d.live()?;
        }
        xtest::fake_input(&d.conn, kind, detail, 0, d.root, x, y, 0)?.check()?;
        Ok(())
    }

    fn release(&mut self) -> Result<()> {
        let mut failed = false;
        if let Some(button) = self.button.take() {
            failed |= self.send(x::BUTTON_RELEASE_EVENT, button, 0, 0).is_err();
        }
        while let Some(code) = self.keys.pop() {
            failed |= self.send(x::KEY_RELEASE_EVENT, code, 0, 0).is_err();
        }
        ensure!(
            !failed,
            "Could not confirm X11 input release. Check the desktop."
        );
        Ok(())
    }

    fn wait_until(&self, deadline: Instant) -> Result<()> {
        loop {
            self.desktop.live()?;
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(());
            }
            thread::sleep(remaining.min(Duration::from_millis(20)));
        }
    }

    fn wait(&self, ms: u16) -> Result<()> {
        self.wait_until(Instant::now() + Duration::from_millis(ms.into()))
    }

    fn target(&self, x: i16, y: i16) -> Result<()> {
        ensure!(
            self.desktop.cursor()? == (x, y),
            "System pointer could not reach target"
        );
        let Some(guard) = self.guard else {
            return Ok(());
        };
        self.desktop.check_window(Some(guard))?;
        let expected = window_id(guard)?;
        let d = self.desktop;
        let mut dest = d.root;
        for _ in 0..64 {
            let next = x::translate_coordinates(&d.conn, d.root, dest, x, y)?.reply()?;
            if !next.same_screen || next.child == 0 {
                break;
            }
            if next.child == expected {
                return Ok(());
            }
            dest = next.child;
        }
        bail!("Target window is covered. Observe again.")
    }

    fn approach(&self, p: &Pointer) -> Result<(i16, i16)> {
        let (Some(x), Some(y)) = (p.x, p.y) else {
            return self.desktop.cursor();
        };
        if let Some(path) = &p.motion {
            path.play(
                self.desktop.cursor()?,
                (x, y),
                self.monitors,
                |at, point| {
                    self.wait_until(at)?;
                    if let Some((px, py)) = point {
                        self.send(x::MOTION_NOTIFY_EVENT, 0, px, py)?;
                    }
                    Ok(())
                },
            )?;
        } else if self.button.is_none()
            && let Some(dir) = &self.desktop.lease
        {
            let stamp = clock_gettime(ClockId::Monotonic);
            let _ = fs::write(
                dir.join("jump"),
                format!("{x} {y} {}.{:09}", stamp.tv_sec, stamp.tv_nsec),
            );
        }
        self.send(x::MOTION_NOTIFY_EVENT, 0, x, y)?;
        Ok((x, y))
    }

    fn step(&mut self, step: &Step, auto_activate: bool) -> Result<()> {
        self.desktop.live()?;
        let p = match step {
            Step::Wait { ms } => return self.wait(*ms),
            Step::Mouseup { .. } => return self.release(),
            Step::Paste { text, focus_id } => {
                if let Some(w) = self.guard {
                    self.desktop.prepare_keyboard(w, auto_activate)?;
                }
                return super::clipboard::temporary(
                    self.desktop,
                    text,
                    focus_id.as_deref(),
                    self.guard,
                )
                .map(drop);
            }
            Step::Key { .. } | Step::Type { .. } => {
                if let Some(w) = self.guard {
                    self.desktop.prepare_keyboard(w, auto_activate)?;
                }
                return self.keyboard(step, || Ok(()));
            }
            Step::Move(p) | Step::Scroll(p) | Step::Click(p) | Step::Mousedown(p) => p,
        };
        let (x, y) = self.approach(p)?;
        if self.button.is_some() {
            return Ok(());
        }
        self.target(x, y)?;
        if matches!(step, Step::Move(_)) {
            return Ok(());
        }
        if !p.modifiers.is_empty() {
            self.modifiers(&p.modifiers)?;
        }
        let scroll = matches!(step, Step::Scroll(_));
        let (button, count) = if scroll {
            let delta = p.delta.context("Missing scroll delta")?;
            (if delta > 0 { 5 } else { 4 }, delta.unsigned_abs())
        } else {
            (number(p.button), p.count)
        };
        for n in 0..count {
            if n > 0 {
                self.wait(if scroll { 20 } else { 80 })?;
            }
            self.send(x::MOTION_NOTIFY_EVENT, 0, x, y)?;
            self.target(x, y)?;
            self.send(x::BUTTON_PRESS_EVENT, button, 0, 0)?;
            self.button = Some(button);
            if matches!(step, Step::Mousedown(_)) {
                return Ok(());
            }
            self.wait(p.hold_ms.unwrap_or(16))?;
            self.send(x::BUTTON_RELEASE_EVENT, button, 0, 0)?;
            self.button = None;
        }
        self.release()
    }
}

impl Drop for Input<'_> {
    fn drop(&mut self) {
        let _ = self.release();
    }
}
