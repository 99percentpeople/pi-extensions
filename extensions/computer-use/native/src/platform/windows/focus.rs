use super::{Window, describe};
use crate::receiver::Transition;
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use windows::Win32::{
    System::{Com::*, Ole::*},
    UI::Accessibility::*,
};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::{Input::Ime::ImmGetDefaultIMEWnd, WindowsAndMessaging::*},
};

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}
// The worker is single-threaded. Release UIA interfaces before their apartment.
thread_local! {
    static AUTOMATION: Option<(IUIAutomation, Apartment)> = initialize();
}
fn initialize() -> Option<(IUIAutomation, Apartment)> {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok()?;
        let apartment = Apartment;
        let api = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
        Some((api, apartment))
    }
}

pub fn available() -> bool {
    AUTOMATION.with(Option::is_some)
}

pub(super) fn automation() -> Result<IUIAutomation> {
    AUTOMATION
        .with(|state| state.as_ref().map(|(api, _)| api.clone()))
        .context("UI Automation unavailable")
}

pub(super) fn runtime_id(element: &IUIAutomationElement) -> Result<String> {
    struct Id(*mut SAFEARRAY);
    impl Drop for Id {
        fn drop(&mut self) {
            unsafe {
                let _ = SafeArrayDestroy(self.0);
            }
        }
    }
    // GetRuntimeId transfers a one-dimensional SAFEARRAY of 32-bit integers.
    unsafe {
        let ptr = element.GetRuntimeId()?;
        ensure!(!ptr.is_null(), "Missing focus identity");
        let id = Id(ptr);
        ensure!(
            SafeArrayGetDim(id.0) == 1 && SafeArrayGetElemsize(id.0) == 4,
            "Invalid focus identity"
        );
        let start = SafeArrayGetLBound(id.0, 1)?;
        let end = SafeArrayGetUBound(id.0, 1)?;
        ensure!(
            (0..256).contains(&(i64::from(end) - i64::from(start))),
            "Invalid focus identity"
        );
        let mut values = Vec::new();
        for index in start..=end {
            let mut value = 0_i32;
            SafeArrayGetElement(id.0, &index, (&mut value as *mut i32).cast())?;
            values.push(value.to_string());
        }
        Ok(values.join("."))
    }
}

pub(super) fn role(id: i32) -> String {
    // UIA's contiguous control type range begins at UIA_ButtonControlTypeId.
    let types = [
        "Button",
        "Calendar",
        "CheckBox",
        "ComboBox",
        "Edit",
        "Hyperlink",
        "Image",
        "ListItem",
        "List",
        "Menu",
        "MenuBar",
        "MenuItem",
        "ProgressBar",
        "RadioButton",
        "ScrollBar",
        "Slider",
        "Spinner",
        "StatusBar",
        "Tab",
        "TabItem",
        "Text",
        "ToolBar",
        "ToolTip",
        "Tree",
        "TreeItem",
        "Custom",
        "Group",
        "Thumb",
        "DataGrid",
        "DataItem",
        "Document",
        "SplitButton",
        "Window",
        "Pane",
        "Header",
        "HeaderItem",
        "Table",
        "TitleBar",
        "Separator",
        "SemanticZoom",
        "AppBar",
    ];
    let name = types
        .get(id.wrapping_sub(UIA_ButtonControlTypeId.0) as usize)
        .unwrap_or(&"Custom");
    format!("ControlType.{name}")
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Focus {
    pub window: Window,
    pub focus_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub element: Option<Value>,
    #[serde(skip)]
    pub handles: (HWND, HWND),
    #[serde(skip)]
    pub(super) has_runtime_id: bool,
}

impl Focus {
    pub(super) fn snapshot(&self) -> Value {
        let mut result = json!(self);
        let native = super::editor::available(self);
        let writable = self.writable(native);
        result["textInput"] = writable.into();
        result["nativeInsert"] = (writable && native).into();
        result
    }
    // Explicit focus observation only. The IME belongs to the foreground
    // thread, not this helper. Query mode flags only; never request composition
    // text, change input methods, or delay a guarded dispatch for a probe.
    pub(super) fn ime_mode(&self) -> &'static str {
        if self.protected() || handles().ok() != Some(self.handles) {
            return "unknown";
        }
        let ime = unsafe { ImmGetDefaultIMEWnd(self.handles.1) };
        if ime.is_null() || super::process(ime) != Some(self.window.pid) {
            return "unknown";
        }
        const IMC_GETOPENSTATUS: usize = 5;
        const IMC_GETCONVERSIONMODE: usize = 1;
        let query = |command| {
            let mut result = 0;
            let ok = unsafe {
                SendMessageTimeoutW(
                    ime,
                    WM_IME_CONTROL,
                    command,
                    0,
                    SMTO_ABORTIFHUNG | SMTO_BLOCK | SMTO_ERRORONEXIT,
                    40,
                    &mut result,
                )
            };
            (ok != 0).then_some(result)
        };
        let mode = crate::windows_keys::ime_mode(query(IMC_GETOPENSTATUS), || {
            query(IMC_GETCONVERSIONMODE)
        });
        if handles().ok() == Some(self.handles) {
            mode
        } else {
            "unknown"
        }
    }
    fn matches(&self, guard: &Window, transition: Transition<'_>) -> bool {
        transition.accepts_frame(guard, &self.window, true)
            || (!matches!(transition, Transition::Pinned(_))
                && super::owned_panel(guard, &self.window)
                && self.element.as_ref().is_some_and(|e| {
                    e["role"] == "ControlType.Edit"
                        && e["enabled"] == true
                        && e["password"] == false
                        && e["pid"] == guard.pid
                }))
    }
    // A UIA tab query can block. Recheck the receiver after the query and
    // before allowing the first keystroke under a changed title.
    pub(super) fn recheck_document(&self) -> Result<()> {
        let current = read_details(false)?;
        ensure!(
            current.window == self.window
                && current.handles == self.handles
                && current.focus_id == self.focus_id
                && current.element == self.element
                && !current.protected(),
            "Selected tab or editor changed. Observe again."
        );
        Ok(())
    }
    pub(super) fn accepts_text(&self) -> bool {
        self.writable(super::editor::available(self))
    }
    pub(super) fn writable(&self, native: bool) -> bool {
        !self.protected()
            && self.element.as_ref().is_some_and(|e| {
                crate::receiver::text_receiver(
                    e["role"].as_str().unwrap_or_default(),
                    native,
                    e["writable"].as_bool(),
                )
            })
    }
    pub(super) fn protected(&self) -> bool {
        self.element
            .as_ref()
            .is_none_or(|e| e["password"] != false || e["enabled"] != true)
    }
}

pub fn handles() -> Result<(HWND, HWND)> {
    let mut gui = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    ensure!(
        unsafe { GetGUIThreadInfo(0, &mut gui) } != 0,
        "Windows did not return foreground thread information. Check windows."
    );
    ensure!(
        !gui.hwndActive.is_null() && !gui.hwndFocus.is_null(),
        "No active window or keyboard focus. Check windows and any open menu or dialog."
    );
    ensure!(
        unsafe { GetForegroundWindow() } == gui.hwndActive
            && unsafe { GetAncestor(gui.hwndFocus, GA_ROOT) } == gui.hwndActive,
        "Foreground window and keyboard focus disagree. Check focus and windows again."
    );
    Ok((gui.hwndActive, gui.hwndFocus))
}

// Standalone input has already settled during preparation. Recheck its
// exact frame and caller-supplied focus pin at dispatch, without waiting again.
pub(super) fn prepared(guard: &Window) -> Result<Focus> {
    let target = read_details(false)?;
    ensure!(
        target.matches(guard, Transition::Initial)
            && unsafe { super::IsWindowEnabled(target.handles.0) } != 0,
        "Focus changed. Check the target window again."
    );
    Ok(target)
}

impl super::Desktop {
    pub(super) fn keyboard_target(
        &self,
        guard: Option<&Window>,
        allowed: bool,
        transition: Transition<'_>,
    ) -> Result<Focus> {
        let Some(w) = guard else {
            return read();
        };
        if allowed {
            super::window::activate(self, w, true)?;
        }
        // The foreground HWND may already be right while a previous click or
        // Ctrl+L is still changing the UIA receiver. Pin the settled field for
        // this step only. Never follow another window or resend the shortcut.
        let hwnd = w.id.parse::<isize>()? as HWND;
        crate::receiver::settle(
            || {
                self.live()?;
                // The edit marker can flip between *any* two observations.
                // Always compare against the original guard, not a rolling title.
                let current = describe(hwnd).context("Window changed. Observe again.")?;
                let foreground = unsafe { GetForegroundWindow() } == hwnd;
                ensure!(transition.accepts_frame(w, &current, foreground), "Window changed. Observe again.");
                ensure!(
                    unsafe { super::IsWindowEnabled(hwnd) } != 0,
                    "Window disabled. Select the active dialog."
                );
                Ok(())
            },
            || read_details(false).ok().filter(|f| f.matches(w, transition)),
            |a, b| a.window == b.window && a.focus_id == b.focus_id && a.handles == b.handles && a.element == b.element,
        )?
        .context(if allowed {
            "Focus changed or did not settle in the requested window. Check focus or select the new dialog."
        } else {
            "Focus changed. Automatic activation is disabled for this step. Check focus or select the new dialog."
        })
    }
}

pub(super) fn hint() -> Option<crate::receiver::Hint> {
    let f = read_details(false).ok()?;
    // A window-only sample while UIA is initializing is not a field pin.
    if available() && f.element.is_none() {
        return None;
    }
    let role = f
        .element
        .as_ref()
        .and_then(|e| e["role"].as_str())
        .map(str::to_owned);
    Some(crate::receiver::Hint {
        window: f.window.id,
        focus_id: f.focus_id,
        role,
    })
}

pub fn read() -> Result<Focus> {
    read_details(true)
}

fn read_details(metadata: bool) -> Result<Focus> {
    let pair = handles()?;
    ensure!(
        unsafe { IsIconic(pair.0) } == 0,
        "Foreground window is minimized. Check windows before continuing."
    );
    let window = super::describe_window(pair.0)?;
    // Include the process and direct owner so a reparented palette cannot
    // reuse the preparation token on the actual dispatch or a later part.
    let mut focus_id = format!(
        "win:{}:{}:{}:{}",
        window.id,
        pair.1 as isize,
        window.pid,
        window.owner.as_deref().unwrap_or("-")
    );
    let mut has_runtime_id = false;
    let element = AUTOMATION.with(|uia| -> Option<Value> {
        let (uia, _) = uia.as_ref()?;
        unsafe {
            let e = uia.GetFocusedElement().ok()?;
            // Never request a password name, text, or ValuePattern. Unknown
            // protection state cannot authorize literal typing either.
            let password = e.CurrentIsPassword().map(|b| b.as_bool()).unwrap_or(true);
            let pid = e.CurrentProcessId().ok()?;
            if pid <= 0 || !e.CurrentHasKeyboardFocus().is_ok_and(|b| b.as_bool()) {
                return None;
            }
            if let Ok(id) = runtime_id(&e) {
                has_runtime_id = true;
                focus_id.push(':');
                focus_id.push_str(&id);
            }
            let mut info = json!({
                "password": password,
                "pid": pid,
                "role": role(e.CurrentControlType().map(|id| id.0).unwrap_or(0)),
                "enabled": e.CurrentIsEnabled().is_ok_and(|v| v.as_bool())
            });
            // Query only the provider's read-only flag, never Value or text.
            if !password
                && info["enabled"] == true
                && let Ok(Some(read_only)) = super::uia::boolean(&e, UIA_ValueIsReadOnlyPropertyId)
            {
                info["writable"] = (!read_only).into();
            }
            if !metadata {
                return Some(info);
            }
            if !password && let Ok(name) = e.CurrentName() {
                info["name"] = json!(name.to_string().chars().take(160).collect::<String>());
            }
            if let Ok(r) = e.CurrentBoundingRectangle()
                && let Some(bounds) = super::rect(windows_sys::Win32::Foundation::RECT {
                    left: r.left,
                    top: r.top,
                    right: r.right,
                    bottom: r.bottom,
                })
            {
                info["bounds"] = json!(bounds);
            }
            Some(info)
        }
    });
    ensure!(handles()? == pair, "Focus changed. Run focus again.");
    Ok(Focus {
        window,
        focus_id,
        element,
        handles: pair,
        has_runtime_id,
    })
}
