mod bitmap;
mod clipboard;
mod editor;
mod events;
mod focus;
mod input;
mod lease;
mod overlay;
mod session;
mod uia;
mod window;

use crate::{
    hud::Point,
    protocol::{Action, Rect, Request, Window},
};
use anyhow::{Context, Result, ensure};
pub use events::EventWait;
use lease::Lease;
pub use overlay::overlay;
use serde::Serialize;
use serde_json::{Value, json};
use session::Session;
use std::{
    ptr::{null, null_mut},
    sync::atomic::AtomicBool,
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{GetLastError, HWND, POINT, RECT, SetLastError},
    Graphics::Gdi::*,
    System::{Console::*, Pipes::PeekNamedPipe},
    UI::{HiDpi::*, Input::KeyboardAndMouse::IsWindowEnabled, WindowsAndMessaging::*},
};

pub fn execute(req: Request, cancelled: &AtomicBool, serve: bool) -> Result<Vec<u8>> {
    let session = Session::begin(req.session)?;
    let desktop = Desktop {
        session,
        lease: req.lease.as_deref().map(Lease::open).transpose()?,
        watch_pipe: serve
            && matches!(
                req.action,
                Action::Input(_)
                    | Action::PrepareKeyboard { .. }
                    | Action::Sequence { .. }
                    | Action::WaitUntil
                    | Action::Inspect
                    | Action::Browser(_)
                    | Action::Uia { .. }
                    | Action::Window { .. }
                    | Action::Clipboard { .. }
                    | Action::Insert { .. }
            ),
    };
    desktop.live()?;
    let input = matches!(
        req.action,
        Action::Input(_)
            | Action::Browser(_)
            | Action::Sequence { .. }
            | Action::Uia { .. }
            | Action::Window { .. }
            | Action::Insert { .. }
            | Action::Clipboard {
                op: crate::protocol::ClipboardOp::Paste { .. }
                    | crate::protocol::ClipboardOp::Copy { .. }
                    | crate::protocol::ClipboardOp::PasteCurrent { .. }
            }
    );
    ensure!(input || req.after.is_none(), "Invalid capture request");
    ensure!(
        input || req.event_wait.is_none() || matches!(req.action, Action::WaitUntil),
        "Unexpected event wait"
    );
    let mut result = match &req.action {
        Action::Status | Action::Windows | Action::Focus => desktop.status(&req.action)?,
        Action::PrepareKeyboard { auto_activate } => {
            let w = req.guard.as_ref().context("Missing keyboard window")?;
            let focused = desktop.keyboard_target(
                Some(w),
                *auto_activate,
                crate::receiver::Transition::Initial,
            )?;
            let mut result = desktop.status(&Action::Status)?;
            result["focused"] = focused.snapshot();
            result
        }
        Action::Screenshot(area) => {
            check_window(req.guard.as_ref())?;
            return desktop.capture(*area, vec![]);
        }
        Action::Inspect => uia::inspect(
            &desktop,
            req.guard.as_ref().context("Select a UIA window")?,
            req.control.as_ref(),
        )?,
        Action::WaitUntil => {
            let spec = req.event_wait.as_ref().context("Missing desktop event")?;
            events::Listener::subscribe(&desktop, spec, false)?.wait(&desktop)?
        }
        Action::Input(_)
        | Action::Browser(_)
        | Action::Sequence { .. }
        | Action::Uia { .. }
        | Action::Window { .. }
        | Action::Insert { .. }
        | Action::Clipboard { .. } => {
            if let Some(after) = &req.after {
                ensure!(after.settle_ms <= 1000, "Invalid settle delay");
                layout(&after.monitors)?;
                bitmap::check_area(after.area)?;
            }
            let listener = req
                .event_wait
                .as_ref()
                .map(|spec| events::Listener::subscribe(&desktop, spec, true))
                .transpose()?;
            desktop.live()?;
            let mut value = match &req.action {
                Action::Uia { element, operation } => uia::act(
                    &desktop,
                    req.guard.as_ref().context("Select a UIA window")?,
                    element,
                    *operation,
                )?,
                Action::Window { op } => {
                    window::manage(&desktop, req.guard.as_ref().context("Missing window")?, op)?
                }
                Action::Clipboard { op } => clipboard::run(&desktop, op)?,
                Action::Browser(input) => {
                    let w = req.guard.as_ref().context("Select a window")?;
                    crate::browser::act(input, w, cancelled, || {
                        desktop.live()?;
                        ensure!(
                            describe(unsafe { GetForegroundWindow() }).as_ref() == Some(w),
                            "Select the foreground window"
                        );
                        Ok(())
                    })?
                }
                Action::Insert {
                    text,
                    focus_id,
                    verify_text,
                } => {
                    crate::protocol::check_text(text, false)?;
                    let target = focus::read()?;
                    ensure!(
                        target.focus_id == *focus_id && target.accepts_text(),
                        "Focus changed or no verified text field. No text sent."
                    );
                    ensure!(
                        editor::insert(&desktop, &target, text, *verify_text)?,
                        "Direct insertion requires a supported multiline editor"
                    );
                    json!({"sent":true,"typeMethod":"replaceSelection","verified":verify_text})
                }
                _ => desktop.input(&req)?,
            };
            if let Some(listener) = listener {
                value["waitFor"] = listener.wait(&desktop).map_err(|e| {
                    anyhow::anyhow!(
                        "Input dispatched but event wait failed. Observe before retrying: {e}"
                    )
                })?;
            }
            value
        }
    };
    crate::receiver::after(&req.action, &mut result, || {
        crate::receiver::settle(|| desktop.live(), focus::hint, PartialEq::eq)
    })?;
    if let Some(after) = req.after {
        return (|| -> Result<_> {
            desktop.wait(after.settle_ms)?;
            layout(&after.monitors)?;
            result["cursor"] = cursor_json()?;
            let mut prefix = serde_json::to_vec(&result)?;
            prefix.push(b'\n');
            desktop.capture(after.area, prefix)
        })()
        .map_err(|e| {
            anyhow::anyhow!("Action completed but capture failed. Observe before retrying: {e}")
        });
    }
    desktop.live()?;
    Ok(serde_json::to_vec(&result)?)
}

struct Desktop {
    session: Session,
    lease: Option<Lease>,
    watch_pipe: bool,
}
impl Desktop {
    fn live(&self) -> Result<()> {
        self.session.check()?;
        if let Some(lease) = &self.lease {
            lease.check()?;
        }
        if self.watch_pipe {
            // A closed SSH or parent pipe revokes a running gesture. In once
            // mode the end of stdin is normal and not a cancellation signal.
            ensure!(
                unsafe {
                    PeekNamedPipe(
                        GetStdHandle(STD_INPUT_HANDLE),
                        null_mut(),
                        0,
                        null_mut(),
                        null_mut(),
                        null_mut(),
                    )
                } != 0,
                "Computer input cancelled: worker disconnected"
            );
        }
        Ok(())
    }
    fn until(&self, end: Instant) -> Result<()> {
        loop {
            self.live()?;
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(());
            }
            thread::sleep(left.min(Duration::from_millis(20)));
        }
    }
    fn wait(&self, ms: u16) -> Result<()> {
        self.until(Instant::now() + Duration::from_millis(ms.into()))
    }

    fn status(&self, action: &Action) -> Result<Value> {
        let uia = focus::available();
        let mut result = json!({
            "windowsSessionId": self.session.id, "monitors": monitors()?, "cursor": cursor_json()?,
            "mouse": true, "keyboard": true, "focusAvailable": true, "capture": true,
            "platform": "win32", "listWindows": true, "controls":uia.then_some("uia"), "nativeText":uia, "uia": uia, "uiaActions": uia, "nativeEvents": true
        });
        match action {
            Action::Windows => {
                let (visible, minimized): (Vec<_>, Vec<_>) =
                    windows()?.into_iter().partition(|w| unsafe {
                        IsIconic(w.id.parse::<isize>().unwrap_or_default() as HWND) == 0
                    });
                result["windows"] = json!(visible);
                result["minimized"] = json!(minimized);
            }
            Action::Focus => {
                let focused = focus::read()?;
                result["focused"] = focused.snapshot();
                result["focused"]["imeMode"] = focused.ime_mode().into();
            }
            _ => (),
        }
        Ok(result)
    }
}

fn wide(buf: &[u16]) -> String {
    String::from_utf16_lossy(&buf[..buf.iter().position(|&unit| unit == 0).unwrap_or(buf.len())])
}
fn rect(r: RECT) -> Option<Rect> {
    let width = r.right.checked_sub(r.left)?.try_into().ok()?;
    let height = r.bottom.checked_sub(r.top)?.try_into().ok()?;
    if width == 0 || height == 0 {
        return None;
    }
    Some(Rect {
        x: r.left.try_into().ok()?,
        y: r.top.try_into().ok()?,
        width,
        height,
    })
}

#[derive(Serialize)]
struct Monitor {
    id: String,
    primary: bool,
    #[serde(flatten)]
    area: Rect,
    #[serde(skip)]
    scale: f32,
}
fn monitors() -> Result<Vec<Monitor>> {
    unsafe extern "system" fn visit(h: HMONITOR, _: HDC, _: *mut RECT, ctx: isize) -> i32 {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of_val(&info) as u32;
        // cbSize requests MONITORINFOEXW, so pass the entire allocation.
        if unsafe { GetMonitorInfoW(h, std::ptr::from_mut(&mut info).cast()) } == 0 {
            return 0;
        }
        let Some(area) = rect(info.monitorInfo.rcMonitor) else {
            return 0;
        };
        let (mut dx, mut dy) = (0, 0);
        if unsafe { GetDpiForMonitor(h, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) } < 0 || dx == 0 {
            return 0;
        }
        // The callback is synchronous and ctx is the stack-local Vec below.
        unsafe { &mut *(ctx as *mut Vec<Monitor>) }.push(Monitor {
            id: wide(&info.szDevice),
            primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
            area,
            scale: (dx as f32 / 96.).clamp(1., 5.),
        });
        1
    }
    let mut all = vec![];
    ensure!(
        unsafe {
            EnumDisplayMonitors(
                null_mut(),
                null(),
                Some(visit),
                std::ptr::from_mut(&mut all) as isize,
            )
        } != 0
            && !all.is_empty(),
        "Cannot enumerate monitors"
    );
    Ok(all)
}
fn layout(expected: &[Rect]) -> Result<Vec<Monitor>> {
    let current = monitors()?;
    ensure!(
        current.len() == expected.len() && current.iter().all(|m| expected.contains(&m.area)),
        "Displays changed. Observe again."
    );
    Ok(current)
}
fn cursor() -> Result<Point> {
    let mut p = POINT::default();
    ensure!(
        unsafe { GetCursorPos(&mut p) } != 0,
        "Cannot access the interactive pointer"
    );
    Ok((p.x.try_into()?, p.y.try_into()?))
}
fn cursor_json() -> Result<Value> {
    let (x, y) = cursor()?;
    Ok(json!({"x":x,"y":y}))
}
fn describe(h: HWND) -> Option<Window> {
    if unsafe { IsIconic(h) } != 0 {
        return None;
    }
    describe_any(h)
}
fn process(h: HWND) -> Option<u32> {
    let mut pid = 0;
    (unsafe { GetWindowThreadProcessId(h, &mut pid) } != 0 && pid != 0).then_some(pid)
}
fn describe_any(h: HWND) -> Option<Window> {
    describe_window(h).ok()
}
// Focus requests need to distinguish a non-targetable foreground surface
// from a failed activation. Never expose a title or accept an unknown HWND.
fn describe_window(h: HWND) -> Result<Window> {
    let mut title = [0; 241];
    let mut bounds = RECT::default();
    let pid = process(h)
        .context("Foreground window is gone or its process is unavailable. Check windows.")?;
    // A floating command line can be its own top-level HWND with no title.
    // Record only a direct, same-process relationship to a visible root;
    // neither sharing a PID nor sharing a distant ancestor is sufficient.
    let owner = unsafe {
        ensure!(
            IsWindowVisible(h) != 0 && GetAncestor(h, GA_ROOT) == h,
            "Foreground surface is not a visible top-level window. Check windows."
        );
        ensure!(
            GetWindowRect(h, &mut bounds) != 0,
            "Cannot read foreground window bounds. Check windows."
        );
        let parent = GetWindow(h, GW_OWNER);
        let owner = (!parent.is_null()
            && parent != h
            && GetAncestor(h, GA_ROOTOWNER) == parent
            && IsWindowVisible(parent) != 0
            && process(parent) == Some(pid))
        .then(|| (parent as isize).to_string());
        SetLastError(0);
        if GetWindowTextW(h, title.as_mut_ptr(), title.len() as i32) <= 0 {
            ensure!(
                GetLastError() == 0,
                "Cannot read the foreground window title. Check windows."
            );
            ensure!(
                owner.is_some(),
                "Foreground surface is untitled with no verified owner. Check windows or bring the target forward manually."
            );
        }
        owner
    };
    Ok(Window {
        id: (h as isize).to_string(),
        title: wide(&title),
        pid,
        owner,
        bounds: rect(bounds).context("Invalid foreground window bounds. Check windows.")?,
    })
}

// Named popups and modal dialogs require their own ID. An untitled palette
// may stand in for its enabled owner, never the reverse or for a sibling.
fn owned_panel(w: &Window, panel: &Window) -> bool {
    if panel.owner.as_ref() != Some(&w.id) || !panel.title.is_empty() || panel.pid != w.pid {
        return false;
    }
    let (Ok(owner), Ok(hwnd)) = (w.id.parse::<isize>(), panel.id.parse::<isize>()) else {
        return false;
    };
    let mut class = [0; 128];
    unsafe {
        IsWindowEnabled(owner as HWND) != 0
            && IsWindowEnabled(hwnd as HWND) != 0
            && GetClassNameW(hwnd as HWND, class.as_mut_ptr(), class.len() as i32) > 0
            && wide(&class) != "#32770"
    }
}
fn windows() -> Result<Vec<Window>> {
    unsafe extern "system" fn visit(h: HWND, ctx: isize) -> i32 {
        // EnumWindows calls synchronously and never retains this pointer.
        let found = unsafe { &mut *(ctx as *mut Vec<Window>) };
        if let Some(w) = describe_any(h) {
            found.push(w);
        }
        (found.len() < 150) as i32
    }
    let mut all = vec![];
    ensure!(
        unsafe { EnumWindows(Some(visit), std::ptr::from_mut(&mut all) as isize) } != 0
            || all.len() == 150,
        "Cannot enumerate windows"
    );
    Ok(all)
}
fn check_point(guard: &Window, point: POINT) -> Result<()> {
    let root = unsafe { GetAncestor(WindowFromPoint(point), GA_ROOT) };
    ensure!(
        describe(root).is_some_and(|hit| hit == *guard || owned_panel(guard, &hit)),
        "Target window is covered. Observe again."
    );
    Ok(())
}
fn check_window(guard: Option<&Window>) -> Result<()> {
    if let Some(expected) = guard {
        let h = expected.id.parse::<isize>()? as HWND;
        ensure!(
            describe(h).as_ref() == Some(expected),
            "Window changed. Observe again."
        );
    }
    Ok(())
}
