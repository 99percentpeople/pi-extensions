use super::*;
use crate::protocol::WindowOp;

// Explicit activation needs the exact HWND. Keyboard preparation can also
// recognize an owned panel, subject to a final Focus::matches UIA check.
pub(super) fn activate(d: &Desktop, w: &Window, keyboard: bool) -> Result<bool> {
    let hwnd = w.id.parse::<isize>()? as HWND;
    ensure!(!hwnd.is_null(), "Invalid window ID");
    crate::plan::activate(
        true,
        || {
            d.live()?;
            check_window(Some(w))?;
            ensure!(
                unsafe { IsWindowEnabled(hwnd) } != 0,
                "Window disabled. Select the active dialog."
            );
            let active = unsafe { GetForegroundWindow() };
            Ok(active == hwnd
                || keyboard && describe(active).is_some_and(|panel| owned_panel(w, &panel)))
        },
        // Do not attach thread queues, send Alt or click to bypass the OS.
        || Ok(unsafe { SetForegroundWindow(hwnd) } != 0),
    )
}

pub(super) fn manage(d: &Desktop, w: &Window, op: &WindowOp) -> Result<Value> {
    let hwnd = w.id.parse::<isize>()? as HWND;
    if matches!(op, WindowOp::Move { .. } | WindowOp::Resize { .. }) {
        op.validate(&monitors()?.iter().map(|m| m.area).collect::<Vec<_>>())?;
    }
    ensure!(
        !hwnd.is_null()
            && unsafe { GetAncestor(hwnd, GA_ROOT) } == hwnd
            && describe_any(hwnd).as_ref() == Some(w),
        "Managed window changed. Observe again."
    );
    let minimized = unsafe { IsIconic(hwnd) != 0 };
    ensure!(
        !minimized || matches!(op, WindowOp::Activate | WindowOp::Restore),
        "Restore the window first"
    );
    d.live()?;
    let flags = SWP_ASYNCWINDOWPOS | SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER;
    // Respect foreground restrictions. Do not attach queues, synthesize Alt,
    // force termination or synchronously block on an unresponsive process.
    let sent = unsafe {
        match *op {
            WindowOp::Activate => {
                ensure!(!minimized, "Restore the minimized window before activation");
                let sent = activate(d, w, false)?;
                return Ok(json!({"sent":sent,"foreground":true}));
            }
            WindowOp::Minimize => ShowWindowAsync(hwnd, SW_MINIMIZE),
            WindowOp::Maximize => ShowWindowAsync(hwnd, SW_MAXIMIZE),
            WindowOp::Restore => ShowWindowAsync(hwnd, SW_RESTORE),
            WindowOp::Close => PostMessageW(hwnd, WM_CLOSE, 0, 0),
            WindowOp::Move { x, y } => SetWindowPos(
                hwnd,
                null_mut(),
                x.into(),
                y.into(),
                0,
                0,
                flags | SWP_NOSIZE,
            ),
            WindowOp::Resize { width, height } => SetWindowPos(
                hwnd,
                null_mut(),
                0,
                0,
                width.into(),
                height.into(),
                flags | SWP_NOMOVE,
            ),
        }
    };
    ensure!(
        sent != 0,
        "Window request not confirmed. Observe before retrying."
    );
    Ok(json!({"sent":true}))
}
