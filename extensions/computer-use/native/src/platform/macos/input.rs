use super::{Desktop, Point, Window, check_window, cursor, cursor_json, focus, layout, session};
use crate::{
    plan::validate,
    protocol::{Button, MacChord, Pointer, Rect, Request, Step},
    quartz, unix,
};
use anyhow::{Context, Result, bail, ensure};
use objc2_core_foundation::CGPoint;
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags as Flags, CGEventTapLocation, CGEventType as Kind,
    CGMouseButton as Mouse, CGPreflightPostEventAccess, CGScrollEventUnit,
};
use serde_json::{Value, json};
use std::{
    fs, thread,
    time::{Duration, Instant},
};

fn flags(names: &[String]) -> Result<Flags> {
    let mut out = Flags::empty();
    for name in names {
        out |= match name.as_str() {
            "shift" => Flags::MaskShift,
            "ctrl" => Flags::MaskControl,
            "alt" => Flags::MaskAlternate,
            "meta" => Flags::MaskCommand,
            _ => bail!("Invalid modifier"),
        };
    }
    Ok(out)
}
fn kinds(button: Button) -> (Mouse, Kind, Kind, Kind) {
    match button {
        Button::Left => (
            Mouse::Left,
            Kind::LeftMouseDown,
            Kind::LeftMouseDragged,
            Kind::LeftMouseUp,
        ),
        Button::Right => (
            Mouse::Right,
            Kind::RightMouseDown,
            Kind::RightMouseDragged,
            Kind::RightMouseUp,
        ),
        Button::Middle => (
            Mouse::Center,
            Kind::OtherMouseDown,
            Kind::OtherMouseDragged,
            Kind::OtherMouseUp,
        ),
    }
}
fn location(p: Point) -> CGPoint {
    CGPoint::new(p.0.into(), p.1.into())
}
fn post(event: &CGEvent, flags: Flags) {
    // Modifiers are local to these events, never globally latched keys.
    CGEvent::set_flags(Some(event), flags);
    CGEvent::post(CGEventTapLocation::HIDEventTap, Some(event));
}
fn mouse(point: Point, button: Button, kind: Kind, modifiers: Flags, count: u8) -> Result<()> {
    let event = CGEvent::new_mouse_event(None, kind, location(point), kinds(button).0)
        .context("Cannot create pointer event")?;
    CGEvent::set_integer_value_field(
        Some(&event),
        CGEventField::MouseEventClickState,
        count.into(),
    );
    post(&event, modifiers);
    Ok(())
}
pub(super) fn press(code: u16, modifiers: Flags, units: &[u16]) -> Result<()> {
    // Create both halves before posting. A cancellation cannot strand a key.
    let down =
        CGEvent::new_keyboard_event(None, code, true).context("Cannot create keyboard event")?;
    let up =
        CGEvent::new_keyboard_event(None, code, false).context("Cannot create keyboard event")?;
    for event in [down, up] {
        if !units.is_empty() {
            // The slice contains one complete scalar and is copied by Quartz.
            unsafe {
                CGEvent::keyboard_set_unicode_string(
                    Some(&event),
                    units.len() as _,
                    units.as_ptr(),
                );
            }
        }
        post(&event, modifiers);
    }
    Ok(())
}

struct Gesture<'a> {
    d: &'a Desktop<'a>,
    guard: Option<&'a Window>,
    auto_activate: bool,
    monitors: &'a [Rect],
    held: Option<(Button, Flags, u8, Point)>,
}
impl Gesture<'_> {
    fn until(&self, deadline: Instant) -> Result<()> {
        loop {
            self.d.live()?;
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(());
            }
            thread::sleep(left.min(Duration::from_millis(20)));
        }
    }
    fn wait(&self, ms: u16) -> Result<()> {
        self.until(Instant::now() + Duration::from_millis(ms.into()))
    }
    fn keyboard(
        &self,
        expected: Option<&str>,
        chord: Option<&MacChord>,
        text: &str,
        delay: Option<u16>,
    ) -> Result<()> {
        if let Some(w) = self.guard {
            self.d.prepare_keyboard(w, self.auto_activate)?;
        }
        let initial = focus::read()?;
        ensure!(
            expected.is_none_or(|id| id == initial.focus_id)
                && self.guard.is_none_or(|w| *w == initial.window),
            "Focus changed. Run focus again."
        );
        self.d.live()?;
        if let Some(chord) = chord {
            return press(chord.code, flags(&chord.modifiers)?, &[]);
        }
        const PROTECTED: &str =
            "Cannot type into a protected field or a field with unknown protection state";
        ensure!(initial.can_type(), PROTECTED);
        let spacing = delay.map_or(Duration::from_micros(2500), |v| {
            Duration::from_millis(v.into())
        });
        let mut chars = text.chars().peekable();
        let mut after_break = false;
        let mut checked = Instant::now();
        let mut index = 0;
        while let Some(c) = chars.next() {
            let newline = c == '\n';
            if index > 0
                && (newline
                    || after_break
                    || index % 32 == 0
                    || spacing >= Duration::from_millis(10)
                    || checked.elapsed() >= Duration::from_millis(80))
            {
                let current = focus::read()?;
                ensure!(initial.same(&current), "Focus changed. Run focus again.");
                ensure!(current.can_type(), PROTECTED);
                checked = Instant::now();
            }
            self.d.live()?;
            if newline {
                press(36, Flags::empty(), &[])?;
            } else {
                press(0, Flags::empty(), c.encode_utf16(&mut [0; 2]))?;
            }
            if chars.peek().is_some() {
                self.until(
                    Instant::now()
                        + if newline {
                            spacing.max(Duration::from_millis(50))
                        } else {
                            spacing
                        },
                )?;
            }
            after_break = newline;
            index += 1;
        }
        Ok(())
    }
    fn motion(&mut self, p: Point) -> Result<()> {
        self.d.live()?;
        if let Some((button, mods, _, last)) = &mut self.held {
            mouse(p, *button, kinds(*button).2, *mods, 1)?;
            *last = p;
        } else {
            mouse(p, Button::Left, Kind::MouseMoved, Flags::empty(), 1)?;
        }
        Ok(())
    }
    fn approach(&mut self, step: &Pointer) -> Result<Point> {
        let from = cursor()?;
        let (Some(x), Some(y)) = (step.x, step.y) else {
            return Ok(from);
        };
        if let Some(path) = &step.motion {
            path.play(from, (x, y), self.monitors, |at, p| {
                self.until(at)?;
                if let Some(p) = p {
                    self.motion(p)?;
                }
                Ok(())
            })?;
        } else if self.held.is_none()
            && let Some(dir) = &self.d.lease
        {
            let _ = fs::write(dir.join("jump"), format!("{x} {y} {}", unix::now()));
        }
        self.motion((x, y))?;
        self.wait(12)?;
        Ok((x, y))
    }
    fn check(&self, p: Point) -> Result<()> {
        check_window(self.guard, Some(p))?;
        self.d.live()?;
        ensure!(cursor()? == p, "System pointer could not reach target");
        Ok(())
    }
    fn release(&mut self) -> Result<()> {
        if let Some((button, mods, count, last)) = self.held {
            mouse(
                cursor().unwrap_or(last),
                button,
                kinds(button).3,
                mods,
                count,
            )?;
            self.held = None;
            if let Some(dir) = &self.d.lease {
                let _ = fs::remove_file(dir.join("held"));
            }
        }
        Ok(())
    }
    fn step(&mut self, step: &Step) -> Result<()> {
        self.d.live()?;
        let p = match step {
            Step::Wait { ms } => return self.wait(*ms),
            Step::Paste { text, focus_id } => {
                if let Some(w) = self.guard {
                    self.d.prepare_keyboard(w, self.auto_activate)?;
                }
                let target = focus::read()?;
                ensure!(
                    self.guard.is_none_or(|w| *w == target.window)
                        && focus_id.as_ref().is_none_or(|id| *id == target.focus_id),
                    "Focus changed. Run focus again."
                );
                return super::clipboard::run(
                    self.d,
                    &crate::protocol::ClipboardOp::Paste {
                        text: text.clone(),
                        focus_id: target.focus_id,
                    },
                )
                .map(drop);
            }
            Step::Key { chord, focus_id } => {
                return self.keyboard(focus_id.as_deref(), Some(&chord.mac), "", None);
            }
            Step::Type {
                text,
                type_delay_ms,
                focus_id,
            } => return self.keyboard(focus_id.as_deref(), None, text, *type_delay_ms),
            Step::Mouseup { .. } => return self.release(),
            Step::Move(p) | Step::Mousedown(p) | Step::Click(p) | Step::Scroll(p) => p,
        };
        let point = self.approach(p)?;
        if self.held.is_some() {
            return Ok(());
        }
        self.check(point)?;
        if matches!(step, Step::Move(_)) {
            return Ok(());
        }
        let mods = flags(&p.modifiers)?;
        if matches!(step, Step::Scroll(_)) {
            let delta = p.delta.context("Missing scroll delta")?;
            let event = CGEvent::new_scroll_wheel_event2(
                None,
                CGScrollEventUnit::Line,
                1,
                -i32::from(delta),
                0,
                0,
            )
            .context("Cannot create scroll event")?;
            CGEvent::set_location(Some(&event), location(point));
            post(&event, mods);
            return Ok(());
        }
        for n in 1..=p.count {
            if n > 1 {
                self.wait(70)?;
                self.check(point)?;
            }
            if let Some(dir) = &self.d.lease {
                let (button, ..) = kinds(p.button);
                fs::write(dir.join("held"), [button.0 as u8])?;
            }
            self.d.live()?;
            self.held = Some((p.button, mods, n, point));
            mouse(point, p.button, kinds(p.button).1, mods, n)?;
            if matches!(step, Step::Mousedown(_)) {
                return Ok(());
            }
            self.wait(p.hold_ms.unwrap_or(20))?;
            self.release()?;
        }
        Ok(())
    }
}
impl Drop for Gesture<'_> {
    fn drop(&mut self) {
        let _ = self.release();
    }
}
// Only the HUD uses this on exit, after revoking its socket. Normally the
// worker has already released the button and removed the marker itself.
pub(super) fn emergency_release(dir: &std::path::Path) {
    if !dir.join("held").exists() {
        return;
    }
    thread::sleep(Duration::from_millis(40));
    let Ok(data) = fs::read(dir.join("held")) else {
        return;
    };
    let button = match data.as_slice() {
        [0] => Button::Left,
        [1] => Button::Right,
        [2] => Button::Middle,
        _ => return,
    };
    if session().is_ok()
        && let Ok(point) = cursor()
    {
        let _ = mouse(point, button, kinds(button).3, Flags::empty(), 1);
    }
}

pub(super) fn run(d: &Desktop, req: &Request) -> Result<Value> {
    let (steps, sequence) = req.input_steps()?;
    validate(steps, &req.monitors, sequence, |c| {
        quartz::validate_chord(c.mac.code, &c.mac.modifiers)
    })?;
    ensure!(
        CGPreflightPostEventAccess(),
        "Accessibility permission required"
    );
    let keyboard =
        |s: &Step| matches!(s, Step::Type { .. } | Step::Key { .. } | Step::Paste { .. });
    ensure!(
        !steps.iter().any(keyboard) || focus::trusted(),
        "Accessibility permission required for keyboard input"
    );
    if !req.monitors.is_empty() {
        layout(&req.monitors)?;
    }
    let targets = req.targets(|w| check_window(Some(w), None))?;
    let mut gesture = Gesture {
        d,
        guard: targets.default,
        auto_activate: false,
        monitors: &req.monitors,
        held: None,
    };
    for (i, step) in steps.iter().enumerate() {
        gesture.guard = targets.at(i);
        gesture.auto_activate = targets.may_activate(steps, i);
        if let Err(e) = gesture.step(step) {
            gesture.release()?;
            if sequence {
                bail!("Step {}: {e}", i + 1);
            }
            return Err(e);
        }
    }
    if !sequence && keyboard(&steps[0]) {
        return Ok(json!({"sent":true,"typeMethod":"keyboard"}));
    }
    Ok(json!({"cursor":cursor_json()?,"completed":steps.len()}))
}
