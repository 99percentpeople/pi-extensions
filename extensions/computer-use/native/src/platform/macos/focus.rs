//! AX is queried only for focus identity and protection. Never request AXValue,
//! selected text, a password field's title or an unknown field's label.
use super::{Window, rect, windows};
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

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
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
pub fn trusted() -> bool {
    unsafe { AXIsProcessTrusted() }
}
fn attribute(element: &CFType, key: &str) -> Result<Option<CFRetained<CFType>>> {
    let mut ptr = null_mut();
    // Only checked AXUIElement references enter this function. A successful
    // Copy transfers one owned reference. NoValue is not an AX/IPC failure.
    let code =
        unsafe { AXUIElementCopyAttributeValue(element, &CFString::from_str(key), &mut ptr) };
    if code == -25212 {
        return Ok(None);
    } // kAXErrorNoValue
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
    pub fn same(&self, other: &Self) -> bool {
        self.focus_id == other.focus_id
            && match (&self.target, &other.target) {
                (Some(a), Some(b)) => CFEqual(Some(a), Some(b)),
                (None, None) => true,
                _ => false,
            }
    }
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
