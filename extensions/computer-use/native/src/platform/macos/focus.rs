//! AX focus, windows and controls. Never request editable AXValue,
//! selected text, a password field's title or an unknown field's label.
mod tree;
mod window;
use super::{Desktop, Window, rect, windows};
use crate::{protocol::Rect, quartz::Element};
use anyhow::{Context, Result, ensure};
use objc2_core_foundation::{
    CFBoolean, CFEqual, CFGetTypeID, CFRetained, CFString, CFType, CGPoint, CGRect, CGSize,
};
use serde::Serialize;
use std::{
    ffi::c_void,
    ptr::{NonNull, null_mut},
};
pub(super) use tree::controls;
pub(super) use window::{manage, minimized};

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXUIElementCreateApplication(pid: i32) -> *mut CFType;
    fn AXUIElementPerformAction(element: &CFType, action: &CFString) -> i32;
    fn AXUIElementSetAttributeValue(element: &CFType, key: &CFString, value: &CFType) -> i32;
    fn AXValueCreate(kind: u32, data: *const c_void) -> *mut CFType;
    fn AXUIElementCreateSystemWide() -> *mut CFType;
    fn AXUIElementGetTypeID() -> usize;
    fn AXUIElementGetPid(element: &CFType, pid: *mut i32) -> i32;
    fn AXUIElementCopyAttributeValue(
        element: &CFType,
        key: &CFString,
        out: *mut *mut CFType,
    ) -> i32;
    fn AXValueGetTypeID() -> usize;
    fn AXValueGetValue(value: &CFType, kind: u32, data: *mut c_void) -> bool;
}
fn array(el: &CFType, key: &str) -> Result<Vec<CFRetained<CFType>>> {
    let Some(value) = attribute(el, key)? else {
        return Ok(vec![]);
    };
    value
        .downcast_ref::<objc2_core_foundation::CFArray>()
        .context("Invalid AX children")?;
    // AXChildren/AXWindows are arrays of Core Foundation objects. Verify
    // each CF type before passing it to an AXUIElement function.
    let list: CFRetained<objc2_core_foundation::CFArray<CFType>> =
        unsafe { CFRetained::cast_unchecked(value) };
    list.iter()
        .take(201)
        .map(|v| {
            ensure!(
                CFGetTypeID(Some(&v)) == unsafe { AXUIElementGetTypeID() },
                "Invalid AX child"
            );
            Ok(v)
        })
        .collect()
}
fn flag(el: &CFType, key: &str) -> Option<bool> {
    attribute(el, key)
        .ok()??
        .downcast_ref::<CFBoolean>()
        .map(|v| v.as_bool())
}
fn perform(el: &CFType, name: &str) -> Result<()> {
    ensure!(
        unsafe { AXUIElementPerformAction(el, &CFString::from_str(name)) } == 0,
        "AX action not confirmed. Observe before retrying."
    );
    Ok(())
}
fn set(el: &CFType, key: &str, value: &CFType) -> Result<()> {
    ensure!(
        unsafe { AXUIElementSetAttributeValue(el, &CFString::from_str(key), value) } == 0,
        "AX change not confirmed. Observe before retrying."
    );
    Ok(())
}
fn boolean(value: bool) -> Result<&'static CFBoolean> {
    use objc2_core_foundation::{kCFBooleanFalse, kCFBooleanTrue};
    unsafe {
        if value {
            kCFBooleanTrue
        } else {
            kCFBooleanFalse
        }
    }
    .context("Missing AX boolean")
}
pub fn trusted() -> bool {
    unsafe { AXIsProcessTrusted() }
}
#[derive(Debug)]
struct Unsupported;
impl std::fmt::Display for Unsupported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Unsupported Accessibility attribute")
    }
}
impl std::error::Error for Unsupported {}
fn attribute(element: &CFType, key: &str) -> Result<Option<CFRetained<CFType>>> {
    let mut ptr = null_mut();
    // Only checked AXUIElement references enter this function. A successful
    // Copy transfers one owned reference. NoValue is not an AX/IPC failure.
    let code =
        unsafe { AXUIElementCopyAttributeValue(element, &CFString::from_str(key), &mut ptr) };
    // Leaf elements may legitimately lack AXChildren. Distinguish a
    // documented unsupported attribute from provider/IPC failure.
    if code == -25212 || (code == -25205 && key == "AXChildren") {
        return Ok(None);
    }
    if code == -25205 {
        return Err(Unsupported.into());
    }
    ensure!(code == 0, "Cannot determine Accessibility attribute");
    let ptr = NonNull::new(ptr).context("Missing Accessibility attribute")?;
    Ok(Some(unsafe { CFRetained::from_raw(ptr) }))
}
fn child(element: &CFType, key: &str) -> Result<CFRetained<CFType>> {
    let value = attribute(element, key)?.context("No focused Accessibility element")?;
    ensure!(
        CFGetTypeID(Some(&value)) == unsafe { AXUIElementGetTypeID() },
        "Invalid Accessibility element"
    );
    Ok(value)
}
fn string(element: &CFType, key: &str) -> Result<Option<String>> {
    attribute(element, key)?
        .map(|value| {
            value
                .downcast_ref::<CFString>()
                .map(ToString::to_string)
                .context("Invalid Accessibility string")
        })
        .transpose()
}
fn bounds(el: &CFType) -> Option<Rect> {
    let p = attribute(el, "AXPosition").ok()??;
    let s = attribute(el, "AXSize").ok()??;
    let mut origin = CGPoint::default();
    let mut size = CGSize::default();
    // AXValueGetValue checks its discriminator before copying a CGPoint (1)
    // or CGSize (2) into the matching output storage.
    unsafe {
        if CFGetTypeID(Some(&p)) != AXValueGetTypeID()
            || CFGetTypeID(Some(&s)) != AXValueGetTypeID()
            || !AXValueGetValue(&p, 1, std::ptr::from_mut(&mut origin).cast())
            || !AXValueGetValue(&s, 2, std::ptr::from_mut(&mut size).cast())
        {
            return None;
        }
    }
    rect(CGRect::new(origin, size)).ok()
}
fn same_frame(a: Rect, b: Rect) -> bool {
    a.x.abs_diff(b.x) <= 1
        && a.y.abs_diff(b.y) <= 1
        && a.width.abs_diff(b.width) <= 1
        && a.height.abs_diff(b.height) <= 1
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Focus {
    pub window: Window,
    pub focus_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    element: Option<Element>,
    #[serde(skip)]
    target: Option<CFRetained<CFType>>,
}
impl Focus {
    pub fn can_type(&self) -> bool {
        self.element.as_ref().is_some_and(Element::can_type)
    }
    pub fn native_insert(&self) -> bool {
        self.can_type()
            && self
                .target
                .as_ref()
                .is_some_and(|el| tree::settable(el, "AXSelectedText"))
    }
    pub fn same(&self, other: &Self) -> bool {
        self.focus_id == other.focus_id
            && match (&self.target, &other.target) {
                (Some(a), Some(b)) => CFEqual(Some(a), Some(b)),
                (None, None) => true,
                _ => false,
            }
    }
}
pub(super) fn insert(d: &Desktop, text: &str, id: &str) -> Result<()> {
    crate::protocol::check_text(text, false)?;
    let initial = read()?;
    ensure!(
        initial.can_type() && initial.focus_id == id,
        "Focus changed or protected field"
    );
    let el = initial.target.as_ref().context("No AX target")?;
    ensure!(
        tree::settable(el, "AXSelectedText"),
        "Direct AX insertion unavailable"
    );
    let current = read()?;
    ensure!(
        current.can_type() && initial.same(&current),
        "Focus changed or protected field"
    );
    d.live()?;
    set(el, "AXSelectedText", &CFString::from_str(text))
}
pub(super) fn hint() -> Option<crate::receiver::Hint> {
    let f = read().ok()?;
    Some(crate::receiver::Hint {
        window: f.window.id,
        focus_id: f.focus_id,
        role: f.element.map(|e| e.role),
    })
}

pub fn read() -> Result<Focus> {
    ensure!(trusted(), "Accessibility permission required");
    let system = NonNull::new(unsafe { AXUIElementCreateSystemWide() })
        .context("Cannot open Accessibility")?;
    let system = unsafe { CFRetained::from_raw(system) };
    let app =
        child(&system, "AXFocusedApplication").context("Cannot identify focused application")?;
    let mut pid = 0;
    ensure!(
        unsafe { AXUIElementGetPid(&app, &mut pid) } == 0 && pid > 0,
        "Missing application identity"
    );
    let win = child(&app, "AXFocusedWindow").context("Cannot identify focused window")?;
    let frame = bounds(&win).context("Cannot identify focused window bounds")?;
    let mut matches = windows()?
        .into_iter()
        .filter(|(owner, w)| *owner == pid && same_frame(w.bounds, frame));
    let (_, window) = matches.next().context("Cannot match focused window")?;
    ensure!(
        matches.next().is_none(),
        "Ambiguous focused window. Observe again."
    );
    let mut focus_id = format!("mac:{pid}:{}", window.id);
    let target = child(&app, "AXFocusedUIElement").ok();
    let element = target.as_ref().map(|el| {
        let mut info = Element::read(|key| string(el, key));
        focus_id.push_str(&format!(":{}:{}", info.role, info.identifier));
        if let Some(r) = bounds(el) {
            info.bounds = Some(r);
            focus_id.push_str(&format!(":{}:{}", r.x, r.y));
        }
        if let Ok(Some(v)) = attribute(el, "AXEnabled")
            && let Some(enabled) = v.downcast_ref::<CFBoolean>()
        {
            info.enabled = Some(enabled.as_bool());
        }
        info
    });
    let current_app = child(&system, "AXFocusedApplication")?;
    let current_win = child(&app, "AXFocusedWindow")?;
    ensure!(
        CFEqual(Some(&app), Some(&current_app)) && CFEqual(Some(&win), Some(&current_win)),
        "Focus changed. Run focus again."
    );
    if let Some(el) = &target {
        let current = child(&app, "AXFocusedUIElement")?;
        ensure!(
            CFEqual(Some(el), Some(&current)),
            "Focus changed. Run focus again."
        );
    }
    Ok(Focus {
        window,
        focus_id,
        element,
        target,
    })
}
