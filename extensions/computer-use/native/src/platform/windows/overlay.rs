//! The indicator owns the lease, message loop and the emergency release path.
//! Nothing in the worker waits for the animation or the indicator's stdout.
mod layers;
use super::{
    cursor, events, input, layout,
    lease::{Lease, frequency, timestamp},
    session::{Session, current_id},
};
use crate::{
    hud::{Follower, Frame},
    plan::contains,
    protocol::{Rect, read_message},
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    io::{self, Write},
    sync::atomic::{AtomicBool, Ordering::SeqCst},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::UI::{
    Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE},
    Magnification::*,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    lease: String,
    windows_session_id: Option<u32>,
    #[serde(flatten)]
    action: Action,
}
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase")]
enum Action {
    Renew,
    Dismiss,
    Overlay {
        monitors: Vec<Rect>,
        preview: bool,
        #[serde(default)]
        path: Vec<Frame>,
    },
}
struct CursorMask;
impl CursorMask {
    fn hide() -> Result<Self> {
        ensure!(
            unsafe { MagInitialize() } != 0,
            "Cannot initialize system cursor masking"
        );
        let mask = Self;
        ensure!(
            unsafe { MagShowSystemCursor(0) } != 0,
            "Cannot hide system cursor for the control indicator"
        );
        Ok(mask)
    }
}
impl Drop for CursorMask {
    fn drop(&mut self) {
        unsafe {
            MagShowSystemCursor(1);
            MagUninitialize();
        }
    }
}

pub fn overlay(_: &AtomicBool) -> Result<()> {
    let req: Request =
        read_message(&mut io::stdin().lock())?.context("Missing indicator request")?;
    match req.action {
        Action::Renew => {
            Session::begin(req.windows_session_id)?;
            Lease::open(&req.lease)?.pulse.store(1, SeqCst);
        }
        Action::Dismiss => {
            // Allow revocation even if the original desktop has since locked.
            current_id(req.windows_session_id)?;
            Lease::open(&req.lease)?.alive.store(0, SeqCst);
        }
        Action::Overlay {
            monitors,
            preview,
            path,
        } => {
            let session = Session::begin(req.windows_session_id)?;
            ensure!(
                !preview || !path.is_empty(),
                "Missing indicator preview path"
            );
            let state = Lease::create(&req.lease)?;
            let result = run(&session, &state, &monitors, preview, &path);
            state.alive.store(0, SeqCst);
            // Let a cooperative worker finish releasing first. TerminateProcess
            // and an SSH disconnect can prevent its own cleanup from running.
            if state.release.load(SeqCst) != 0 || state.modifiers.load(SeqCst) != 0 {
                thread::sleep(Duration::from_millis(65));
                input::emergency_release(
                    state.release.swap(0, SeqCst),
                    state.modifiers.swap(0, SeqCst),
                )?;
            }
            result?;
        }
    }
    Ok(())
}
fn run(
    session: &Session,
    state: &Lease,
    areas: &[Rect],
    preview: bool,
    path: &[Frame],
) -> Result<()> {
    let monitors = layout(areas)?;
    let mut layers = layers::Layers::new(&monitors)?;
    let hz = frequency()?;
    let initial = cursor()?;
    let mut follower = Follower::new(initial, timestamp() as f64 / hz);
    let start = Instant::now();
    let mut end = start + Duration::from_secs(if preview { 12 } else { 35 });
    let mut pulse = start + Duration::from_millis(60);
    let mut ready = false;
    let mut mask = None;
    let mut demo = preview;
    let mut out = io::stdout().lock();
    let scale = |f: Frame| {
        monitors
            .iter()
            .find(|m| contains(&[m.area], f.x, f.y))
            .map_or(1., |m| m.scale)
    };
    while Instant::now() < end {
        if ready && state.alive.load(SeqCst) == 0 {
            break;
        }
        events::pump()?;
        let stop = if session.check().is_err() {
            Some("PI-HUD-DESKTOP-LOST")
        } else if unsafe { GetAsyncKeyState(VK_ESCAPE.into()) } < 0 {
            Some("PI-HUD-ESC")
        } else {
            None
        };
        if let Some(reason) = stop {
            state.alive.store(0, SeqCst);
            writeln!(out, "{reason}")?;
            out.flush()?;
            break;
        }
        if !preview && state.pulse.swap(0, SeqCst) != 0 {
            end = Instant::now() + Duration::from_secs(35);
        }
        let real = cursor()?;
        demo &= real == initial;
        if demo {
            let frame = path[(start.elapsed().as_secs_f64() * 60.) as usize % path.len()];
            let size = scale(frame);
            let near = (real.0.abs_diff(frame.x) as f32) < 12. * size
                && (real.1.abs_diff(frame.y) as f32) < 12. * size;
            layers.update(frame, size, !near)?;
        } else {
            let tip = follower.follow(real, timestamp() as f64 / hz, || {
                let stamp = state.stamp.load(SeqCst);
                let point = (state.x.load(SeqCst) as i16, state.y.load(SeqCst) as i16);
                Some((point, stamp as f64 / hz))
            });
            layers.update(tip, scale(tip), true)?;
            if mask.is_none() {
                mask = Some(CursorMask::hide()?);
            }
        }
        if Instant::now() >= pulse {
            ensure!(layers.intact(), "Indicator disconnected");
            if !ready {
                state
                    .capture
                    .store((!preview && layers.exclude()) as u32, SeqCst);
                state.alive.store(1, SeqCst);
                writeln!(out, "PI-HUD-READY")?;
                ready = true;
            } else {
                writeln!(out, ".")?;
            }
            out.flush()?;
            pulse = Instant::now() + Duration::from_millis(250);
        }
        thread::sleep(Duration::from_millis(8));
    }
    state.alive.store(0, SeqCst);
    Ok(())
}
