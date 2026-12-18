//! AutoCAD starts a command on the drawing surface and can transfer focus to
//! a command editor after the first keystroke. This is not a general PID bypass.
use super::{
    Desktop, Window, check_window, describe,
    focus::{self, Focus},
    owned_panel, process, wide,
};
use crate::windows_keys::Receiver;
use anyhow::{Result, ensure};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HWND},
    System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    },
    UI::{Input::KeyboardAndMouse::IsWindowEnabled, WindowsAndMessaging::*},
};

fn class(hwnd: HWND) -> String {
    let mut buf = [0; 256];
    if unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) } <= 0 {
        return String::new();
    }
    wide(&buf)
}

fn process_named(pid: u32, name: &str) -> bool {
    let mut path = [0; 1024];
    let mut len = path.len() as u32;
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return false;
        }
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, path.as_mut_ptr(), &mut len);
        CloseHandle(h);
        ok != 0
            && wide(&path)
                .rsplit('\\')
                .next()
                .is_some_and(|s| s.eq_ignore_ascii_case(name))
    }
}

// Blender's canvas and its custom search field expose the same window-level
// UIA receiver. Never turn literal text into shortcuts on an unknown canvas.
pub(super) fn blender_surface(target: &Focus) -> bool {
    target.handles.0 == target.handles.1
        && target.window.owner.is_none()
        && target
            .element
            .as_ref()
            .is_some_and(|e| e["role"] == "ControlType.Window" && e["pid"] == target.window.pid)
        && process_named(target.window.pid, "blender.exe")
}

fn excel(target: &Focus) -> bool {
    class(target.handles.0).eq_ignore_ascii_case("XLMAIN")
        && process_named(target.window.pid, "excel.exe")
}

// F2 can expose an in-place Pane instead of an Edit. Only a plain Enter
// from that editor may arm a one-step wait for the same workbook's grid.
pub(super) fn excel_editor(target: &Focus) -> bool {
    !target.protected()
        && target.handles.0 != target.handles.1
        && target.element.as_ref().is_some_and(|e| {
            e["pid"] == target.window.pid
                && matches!(
                    e["role"].as_str(),
                    Some("ControlType.Edit" | "ControlType.Pane")
                )
        })
        && excel(target)
}

// Opening Excel's cell editor changes HWND after the first packet. Do
// not silently switch receivers or press F2 (it edits rather than replaces).
pub(super) fn excel_cell(target: &Focus) -> bool {
    target
        .element
        .as_ref()
        .is_some_and(|e| e["role"] == "ControlType.DataItem" && e["pid"] == target.window.pid)
        && excel(target)
}

fn canvas_class(hwnd: HWND) -> bool {
    let name = class(hwnd);
    name.starts_with("Afx:") || name.starts_with("AfxFrameOrView")
}

pub(super) fn starts_on_canvas(target: &Focus, frame: &Window) -> bool {
    target.window == *frame
        && frame.owner.is_none()
        && !target.protected()
        && target.element.as_ref().is_some_and(|e| {
            e["pid"] == frame.pid
                && matches!(
                    e["role"].as_str(),
                    Some(
                        "ControlType.Pane"
                            | "ControlType.Custom"
                            | "ControlType.Document"
                            | "ControlType.Window"
                    )
                )
        })
        && class(target.handles.0).starts_with("AfxMDIFrame")
        && canvas_class(target.handles.1)
        && process(target.handles.1) == Some(frame.pid)
        && process_named(frame.pid, "acad.exe")
}

// No activation, key replay, or search for another window here. Reject a
// foreign foreground even during a momentary loss of keyboard focus.
pub(super) fn observe(
    d: &Desktop,
    frame: &Window,
    canvas: HWND,
    previous: &Focus,
) -> Result<Receiver<Focus>> {
    const CHANGED: &str = "Command focus changed. Observe before retrying.";
    d.live()?;
    check_window(Some(frame))?;
    let root = frame.id.parse::<isize>()? as HWND;
    let active = unsafe { GetForegroundWindow() };
    ensure!(
        unsafe { IsWindowEnabled(root) != 0 && IsChild(root, canvas) != 0 }
            && (active == root || describe(active).is_some_and(|w| owned_panel(frame, &w))),
        CHANGED
    );
    let Ok(current) = focus::read() else {
        return Ok(Receiver::Pending);
    };
    ensure!(
        (current.window == *frame || owned_panel(frame, &current.window))
            && process(current.handles.1) == Some(frame.pid),
        CHANGED
    );
    let Some(element) = &current.element else {
        return Ok(Receiver::Pending);
    };
    ensure!(!current.protected() && element["pid"] == frame.pid, CHANGED);
    if current.focus_id == previous.focus_id
        && current.window == *frame
        && current.handles.1 == canvas
        && canvas_class(canvas)
    {
        return Ok(Receiver::Same);
    }
    // A dynamic edit must descend from the original drawing view. A floating
    // WPF command bar must be a direct, untitled panel of this frame. Both
    // need a stable UIA identity and the real keyboard thread's caret.
    let mut gui = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    let hwnd = current.handles.1;
    let host = class(hwnd);
    let wpf = host.starts_with("HwndWrapper[");
    let dynamic = current.window == *frame
        && unsafe { IsChild(canvas, hwnd) } != 0
        && (wpf || host.eq_ignore_ascii_case("Edit"));
    let floating = wpf && owned_panel(frame, &current.window);
    let tid = unsafe { GetWindowThreadProcessId(root, std::ptr::null_mut()) };
    ensure!(
        (dynamic || floating)
            && tid != 0
            && unsafe {
                IsWindowEnabled(hwnd) != 0
                    && IsWindowVisible(hwnd) != 0
                    && tid == GetWindowThreadProcessId(hwnd, std::ptr::null_mut())
            },
        CHANGED
    );
    if !current.has_runtime_id
        || element["role"] != "ControlType.Edit"
        || unsafe { GetGUIThreadInfo(0, &mut gui) } == 0
        || gui.hwndActive != current.handles.0
        || gui.hwndFocus != current.handles.1
        || gui.hwndCaret != gui.hwndFocus
    {
        return Ok(Receiver::Pending);
    }
    if current.focus_id == previous.focus_id {
        Ok(Receiver::Same)
    } else {
        Ok(Receiver::Editor(current))
    }
}
