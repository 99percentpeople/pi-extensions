use super::super::{list_windows, monitors};
use super::*;
use crate::protocol::WindowOp;
use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication};
use objc2_core_graphics::CGWindowListOption;
use serde_json::{Value, json};

fn candidates(pid: i32) -> Result<Vec<CFRetained<CFType>>> {
    let ptr = NonNull::new(unsafe { AXUIElementCreateApplication(pid) })
        .context("Cannot identify AX application")?;
    let app = unsafe { CFRetained::from_raw(ptr) };
    array(&app, "AXWindows")
}
pub(super) fn resolve(w: &Window, hidden: bool) -> Result<(i32, CFRetained<CFType>)> {
    ensure!(trusted(), "Accessibility permission required");
    let stack = if hidden {
        list_windows(CGWindowListOption::empty())?
    } else {
        windows()?
    };
    let (pid, _) = stack
        .iter()
        .find(|(_, v)| v == w)
        .context("Window changed. Observe again.")?;
    ensure!(
        stack
            .iter()
            .filter(|(p, v)| p == pid && same_frame(v.bounds, w.bounds))
            .count()
            == 1,
        "Ambiguous window"
    );
    let mut found = candidates(*pid)?
        .into_iter()
        .filter(|v| bounds(v).is_some_and(|r| same_frame(w.bounds, r)));
    let el = found.next().context("Cannot match AX window")?;
    ensure!(found.next().is_none(), "Ambiguous AX window");
    Ok((*pid, el))
}
pub(in crate::platform) fn minimized() -> Result<Vec<Window>> {
    let visible = windows()?;
    let mut result = vec![];
    let mut apps = std::collections::HashMap::new();
    for (pid, w) in list_windows(CGWindowListOption::empty())?
        .into_iter()
        .filter(|(_, w)| !visible.iter().any(|(_, v)| v.id == w.id))
        .take(150)
    {
        let wins = apps
            .entry(pid)
            .or_insert_with(|| candidates(pid).unwrap_or_default());
        if wins.iter().any(|v| {
            flag(v, "AXMinimized") == Some(true)
                && bounds(v).is_some_and(|r| same_frame(w.bounds, r))
        }) {
            result.push(w)
        }
    }
    Ok(result)
}
pub(in crate::platform) fn manage(d: &Desktop, w: &Window, op: &WindowOp) -> Result<Value> {
    let (pid, win) = resolve(w, matches!(op, WindowOp::Restore))?;
    op.validate(&monitors()?.iter().map(|m| m.area).collect::<Vec<_>>())?;
    d.live()?;
    match *op {
        WindowOp::Activate => {
            let app = NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
                .context("Application gone")?;
            #[allow(deprecated)]
            let active = app.activateWithOptions(NSApplicationActivationOptions::empty());
            ensure!(active, "Activation not confirmed. Observe again.");
            d.live()?;
            perform(&win, "AXRaise")?;
        }
        WindowOp::Close => perform(&*child(&win, "AXCloseButton")?, "AXPress")?,
        WindowOp::Minimize => set(&win, "AXMinimized", boolean(true)?)?,
        WindowOp::Restore if flag(&win, "AXMinimized") == Some(true) => {
            set(&win, "AXMinimized", boolean(false)?)?
        }
        WindowOp::Restore | WindowOp::Maximize => {
            let requested = matches!(op, WindowOp::Maximize);
            if flag(&win, "AXZoomed").context("Window does not report zoom state")? != requested {
                perform(&*child(&win, "AXZoomButton")?, "AXPress")?;
            }
        }
        WindowOp::Move { .. } | WindowOp::Resize { .. } => {
            let (key, ptr) = match *op {
                WindowOp::Move { x, y } => ("AXPosition", unsafe {
                    AXValueCreate(
                        1,
                        std::ptr::from_ref(&CGPoint::new(x.into(), y.into())).cast(),
                    )
                }),
                WindowOp::Resize { width, height } => ("AXSize", unsafe {
                    AXValueCreate(
                        2,
                        std::ptr::from_ref(&CGSize::new(width.into(), height.into())).cast(),
                    )
                }),
                _ => unreachable!(),
            };
            let value =
                unsafe { CFRetained::from_raw(NonNull::new(ptr).context("Invalid AX geometry")?) };
            set(&win, key, &value)?;
        }
    }
    Ok(json!({"sent":true}))
}
