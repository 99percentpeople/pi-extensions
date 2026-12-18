//! Quartz uses global, top-left-origin points, not Retina backing pixels.
mod capture;
mod clipboard;
mod focus;
mod input;
mod overlay;
pub use overlay::overlay;

use crate::{
    hud::Point,
    protocol::{Action, Rect, Request, Window},
    unix,
};
use anyhow::{Context, Result, ensure};
use objc2::rc::autoreleasepool;
use objc2_core_foundation::{
    CFArray, CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGPoint, CGRect,
    CGSize,
};
use objc2_core_graphics::*;
use rustix::event::{PollFd, PollFlags, poll};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    cell::Cell,
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

type Dict = CFDictionary<CFString, CFType>;
fn number(dict: &Dict, key: &CFString) -> Option<i32> {
    dict.get(key)?.downcast_ref::<CFNumber>()?.as_i32()
}
fn string(dict: &Dict, key: &CFString) -> Option<String> {
    Some(dict.get(key)?.downcast_ref::<CFString>()?.to_string())
}
fn session() -> Result<()> {
    ensure!(
        objc2::available!(macos = 14.0),
        "The Rust helper requires macOS 14 or later"
    );
    let info = CGSessionCopyCurrentDictionary().context("No macOS graphical session")?;
    // Quartz returns CFString keys and CF objects; check each value's type.
    let info: CFRetained<Dict> = unsafe { CFRetained::cast_unchecked(info) };
    let flag = |key, missing| -> Result<bool> {
        let Some(value) = info.get(&CFString::from_str(key)) else {
            return Ok(missing);
        };
        if let Some(flag) = value.downcast_ref::<CFBoolean>() {
            return Ok(flag.as_bool());
        }
        match value.downcast_ref::<CFNumber>().and_then(CFNumber::as_i32) {
            Some(0) => Ok(false),
            Some(1) => Ok(true),
            _ => anyhow::bail!("Unknown macOS session state"),
        }
    };
    let uid = number(&info, &CFString::from_str("kCGSSessionUserIDKey"));
    ensure!(
        flag("kCGSSessionOnConsoleKey", false)?
            && flag("kCGSSessionLoginDoneKey", false)?
            && !flag("CGSSessionScreenIsLocked", false)?
            && uid == Some(rustix::process::geteuid().as_raw() as i32),
        "macOS desktop unavailable: use the active, unlocked graphical session of the same user"
    );
    Ok(())
}
fn point(p: CGPoint) -> Result<Point> {
    let coord = |v: f64| -> Result<i16> {
        ensure!(
            v.is_finite() && (i16::MIN as f64..=i16::MAX as f64).contains(&v.trunc()),
            "Invalid Quartz coordinate"
        );
        Ok(v as i16)
    };
    Ok((coord(p.x)?, coord(p.y)?))
}
fn rect(r: CGRect) -> Result<Rect> {
    let (x, y) = point(r.origin)?;
    let size = |v: f64| -> Result<u16> {
        ensure!(
            (1.0..=u16::MAX as f64).contains(&v),
            "Invalid Quartz bounds"
        );
        Ok(v as u16)
    };
    Ok(Rect {
        x,
        y,
        width: size(r.size.width)?,
        height: size(r.size.height)?,
    })
}
fn cg_rect(x: i32, y: i32, width: u16, height: u16) -> CGRect {
    CGRect::new(
        CGPoint::new(x.into(), y.into()),
        CGSize::new(width.into(), height.into()),
    )
}
fn cursor() -> Result<Point> {
    let event = CGEvent::new(None).context("No interactive cursor")?;
    point(CGEvent::location(Some(&event)))
}
fn cursor_json() -> Result<Value> {
    let (x, y) = cursor()?;
    Ok(json!({"x":x,"y":y}))
}
#[derive(Serialize, PartialEq)]
struct Monitor {
    #[serde(skip)]
    display: u32,
    id: String,
    primary: bool,
    #[serde(flatten)]
    area: Rect,
}
fn monitors() -> Result<Vec<Monitor>> {
    let mut ids = [0; 33];
    let mut count = 0;
    // Reserve a sentinel slot so we never authorize a truncated desktop.
    ensure!(
        unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) }
            == CGError::Success
            && (1..=32).contains(&count),
        "Cannot enumerate active displays"
    );
    let main = CGMainDisplayID();
    let mut list = ids[..count as usize]
        .iter()
        .map(|&id| {
            Ok(Monitor {
                display: id,
                id: id.to_string(),
                primary: id == main,
                area: rect(CGDisplayBounds(id))?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    list.sort_by_key(|m| m.display);
    ensure!(list.iter().any(|m| m.primary), "Missing primary display");
    Ok(list)
}
fn layout(expected: &[Rect]) -> Result<Vec<Monitor>> {
    let actual = monitors()?;
    let mut current: Vec<_> = actual.iter().map(|m| m.area).collect();
    let mut expected = expected.to_vec();
    let order = |r: &Rect| (r.x, r.y, r.width, r.height);
    expected.sort_by_key(order);
    current.sort_by_key(order);
    ensure!(current == expected, "Displays changed. Observe again.");
    Ok(actual)
}
fn windows() -> Result<Vec<(i32, Window)>> {
    list_windows(CGWindowListOption::OptionOnScreenOnly)
}
fn list_windows(scope: CGWindowListOption) -> Result<Vec<(i32, Window)>> {
    let options = scope | CGWindowListOption::ExcludeDesktopElements;
    let info = CGWindowListCopyWindowInfo(options, 0).context("Cannot list macOS windows")?;
    // The CGWindowList API guarantees an array of dictionaries. Keep its
    // front-to-back order when checking occlusion, even beyond the UI limit.
    let list: CFRetained<CFArray<Dict>> = unsafe { CFRetained::cast_unchecked(info) };
    let mut result = Vec::new();
    for item in list.iter() {
        // These constants are framework-owned CFStrings, not input strings.
        unsafe {
            // Keep app palettes and modal panels in the hit-test stack too.
            let levels = [
                kCGNormalWindowLevel,
                kCGFloatingWindowLevel,
                kCGModalPanelWindowLevel,
                kCGUtilityWindowLevel,
            ];
            if !number(&item, kCGWindowLayer).is_some_and(|level| levels.contains(&level)) {
                continue;
            }
            let pid = number(&item, kCGWindowOwnerPID).context("Invalid window owner")?;
            let id = number(&item, kCGWindowNumber).context("Invalid window ID")?;
            let data = item.get(kCGWindowBounds).context("Missing window bounds")?;
            let fields = data
                .downcast_ref::<CFDictionary>()
                .context("Invalid window bounds")?;
            let mut r = CGRect::default();
            ensure!(
                CGRectMakeWithDictionaryRepresentation(Some(fields), &mut r),
                "Invalid window bounds"
            );
            if r.size.width < 1. || r.size.height < 1. {
                continue;
            }
            let title = string(&item, kCGWindowName)
                .or_else(|| string(&item, kCGWindowOwnerName))
                .unwrap_or_default();
            result.push((
                pid,
                Window {
                    id: id.to_string(),
                    title: title.chars().take(240).collect(),
                    bounds: rect(r)?,
                },
            ));
        }
    }
    Ok(result)
}
fn check_window(guard: Option<&Window>, at: Option<Point>) -> Result<()> {
    let Some(w) = guard else { return Ok(()) };
    let stack = windows()?;
    ensure!(
        stack.iter().any(|(_, v)| v == w),
        "Window changed. Observe again."
    );
    if let Some((x, y)) = at {
        let front = stack
            .iter()
            .find(|(_, v)| crate::plan::contains(&[v.bounds], x, y));
        ensure!(
            front.is_some_and(|(_, v)| v == w),
            "Target window is covered. Observe again."
        );
    }
    Ok(())
}
struct Desktop<'a> {
    cancelled: &'a AtomicBool,
    lease: Option<PathBuf>,
    watch_pipe: bool,
    checked: Cell<Instant>,
}
impl Desktop<'_> {
    fn prepare_keyboard(&self, w: &Window, allowed: bool) -> Result<()> {
        ensure!(
            focus::trusted() && CGPreflightPostEventAccess(),
            "Accessibility permission required"
        );
        crate::plan::activate(
            allowed,
            || {
                self.live()?;
                check_window(Some(w), None)?;
                Ok(focus::read().is_ok_and(|f| f.window == *w))
            },
            || focus::manage(self, w, &crate::protocol::WindowOp::Activate).map(|_| true),
        )
        .map(drop)
    }
    fn live(&self) -> Result<()> {
        ensure!(
            !self.cancelled.load(Ordering::Relaxed),
            "Computer input cancelled"
        );
        if self.watch_pipe {
            let stdin = std::io::stdin();
            let mut fds = [PollFd::new(&stdin, PollFlags::empty())];
            ensure!(
                poll(&mut fds, Some(&Default::default()))? == 0,
                "Desktop input pipe closed"
            );
        }
        if let Some(dir) = &self.lease {
            ensure!(unix::is_live(dir), "Computer control stopped");
        }
        if self.checked.get().elapsed() >= Duration::from_millis(50) {
            session()?;
            self.checked.set(Instant::now());
        }
        Ok(())
    }
}
fn status(action: &Action) -> Result<Value> {
    // Preflight only. Never ask the OS to present a permission dialog.
    let capture = CGPreflightScreenCaptureAccess();
    let input = CGPreflightPostEventAccess();
    let ax = focus::trusted();
    let mut result = json!({"monitors":monitors()?,"cursor":cursor_json()?,"capture":capture,
        "platform":"darwin", "inputMonitoring": CGPreflightListenEventAccess(),
        "mouse":input,"keyboard":input && ax,"focusAvailable":ax,"listWindows":true,"uia":false,"controls":ax.then_some("ax"),"nativeText":ax});
    if matches!(action, Action::Windows) {
        if ax {
            result["minimized"] = json!(focus::minimized()?);
        }
        result["windows"] = json!(
            windows()?
                .into_iter()
                .take(150)
                .map(|(_, w)| w)
                .collect::<Vec<_>>()
        );
    } else if matches!(action, Action::Focus) && ax {
        let focused = focus::read()?;
        result["focused"] = json!(focused);
        result["focused"]["nativeInsert"] = focused.native_insert().into();
    }
    Ok(result)
}
pub fn execute(req: Request, cancelled: &AtomicBool, serve: bool) -> Result<Vec<u8>> {
    autoreleasepool(|_| {
        let d = Desktop {
            cancelled,
            lease: req.lease.as_deref().map(unix::lease_dir).transpose()?,
            watch_pipe: serve,
            checked: Cell::new(Instant::now()),
        };
        // Reject a revoked lease before even querying the graphical session.
        d.live()?;
        session()?;
        if !matches!(req.action, Action::Window { .. }) {
            check_window(req.guard.as_ref(), None)?;
        }
        let mut value = match &req.action {
            Action::Status | Action::Windows | Action::Focus => status(&req.action)?,
            Action::PrepareKeyboard { auto_activate } => {
                let w = req.guard.as_ref().context("Missing keyboard window")?;
                d.prepare_keyboard(w, *auto_activate)?;
                let result = status(&Action::Focus)?;
                ensure!(
                    result["focused"]["window"]["id"] == w.id,
                    "Focus changed. Run focus again."
                );
                result
            }
            Action::Screenshot(area) => return capture::capture(&d, *area, req.guard.as_ref()),
            Action::Window { op } => {
                focus::manage(&d, req.guard.as_ref().context("Missing window")?, op)?
            }
            Action::Clipboard { op } => clipboard::run(&d, op)?,
            Action::Browser(input) => {
                let w = req.guard.as_ref().context("Select a Chromium window")?;
                crate::browser::act(input, w, cancelled, || {
                    d.live()?;
                    let (pid, _) = windows()?
                        .into_iter()
                        .find(|(_, v)| v == w)
                        .context("Window changed")?;
                    let id=objc2_app_kit::NSRunningApplication::runningApplicationWithProcessIdentifier(pid).and_then(|app|app.bundleIdentifier()).context("Missing application ID")?;
                    ensure!(
                        matches!(
                            id.to_string().as_str(),
                            "com.google.Chrome"
                                | "org.chromium.Chromium"
                                | "com.microsoft.edgemac"
                                | "com.brave.Browser"
                        ) && focus::read()?.window == *w,
                        "Select a foreground Chromium window"
                    );
                    Ok(())
                })?
            }
            Action::Insert {
                text,
                focus_id,
                verify_text,
            } => {
                ensure!(!verify_text, "Exact AX verification is unavailable");
                focus::insert(&d, text, focus_id)?;
                json!({"sent":true,"typeMethod":"replaceSelection"})
            }
            Action::Inspect | Action::Uia { .. } => focus::controls(&d, &req)?,
            Action::Input(_) | Action::Sequence { .. } => input::run(&d, &req)?,
        };
        crate::receiver::after(&req.action, &mut value, || {
            crate::receiver::settle(|| d.live(), focus::hint, PartialEq::eq)
        })?;
        d.live()?;
        Ok(serde_json::to_vec(&value)?)
    })
}
