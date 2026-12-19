//! In-process COM client on the worker's MTA. Never ask for Text/Value patterns,
//! use provider labels as commands, or synthesize a click for an unavailable pattern.
mod watch;
pub(super) use watch::Watch;

use super::{Desktop, Window, check_window, describe, focus};
use crate::controls::{Item, Operation, Provider, Selector, Toggle, Tree};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::cell::Cell;
use windows::Win32::{
    Foundation::HWND as ComWindow,
    System::Variant::{VT_BOOL, VT_I4},
    UI::Accessibility::*,
};
use windows_core::Interface;
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    UI::{
        Input::KeyboardAndMouse::IsWindowEnabled,
        WindowsAndMessaging::{GA_ROOT, GetAncestor},
    },
};

type Element = IUIAutomationElement;

struct Root {
    api: IUIAutomation,
    hwnd: HWND,
    element: Element,
    process: i32,
}
impl Root {
    fn open(id: &str) -> Result<Self> {
        let hwnd = id.parse::<isize>().context("Invalid UIA window")? as HWND;
        ensure!(
            !hwnd.is_null()
                && unsafe { GetAncestor(hwnd, GA_ROOT) } == hwnd
                && describe(hwnd).is_some_and(|w| w.id == id),
            "UIA requires a visible window"
        );
        let api = focus::automation()?;
        // ElementFromHandle is restricted to the named top-level window. Never
        // substitute the desktop root or the current foreground window.
        let element = unsafe { api.ElementFromHandle(ComWindow(hwnd)) }
            .context("Cannot inspect UIA window")?;
        let process =
            unsafe { element.CurrentProcessId() }.context("Missing UIA process identity")?;
        ensure!(process > 0, "Missing UIA process identity");
        Ok(Self {
            api,
            hwnd,
            element,
            process,
        })
    }
    fn check(&self) -> Result<Window> {
        const CHANGED: &str = "UIA window changed. Inspect again.";
        let window = describe(self.hwnd).context(CHANGED)?;
        // Re-resolve the HWND: a destroyed window can leave a stale provider
        // or the OS can reuse its handle during a wait.
        unsafe {
            let current = self
                .api
                .ElementFromHandle(ComWindow(self.hwnd))
                .context(CHANGED)?;
            ensure!(
                current.CurrentProcessId().context(CHANGED)? == self.process
                    && self
                        .api
                        .CompareElements(&self.element, &current)
                        .context(CHANGED)?
                        .as_bool(),
                CHANGED
            );
        }
        Ok(window)
    }
    fn read(
        &self,
        desktop: &Desktop,
        filter: Option<&Selector>,
        wanted: Option<&str>,
    ) -> Result<Tree<Element>> {
        Tree::read(&self.view(desktop)?, &self.element, filter, wanted)
    }
    fn view<'a>(&self, desktop: &'a Desktop) -> Result<View<'a>> {
        Ok(View {
            desktop,
            window: (self.hwnd as isize).to_string(),
            walker: unsafe { self.api.ControlViewWalker() }
                .context("Cannot read UIA control view")?,
            virtualized: Cell::new(false),
        })
    }
}

struct View<'a> {
    desktop: &'a Desktop,
    window: String,
    walker: IUIAutomationTreeWalker,
    virtualized: Cell<bool>,
}
impl View<'_> {
    fn navigate(&self, node: &Element, first: bool) -> Result<Option<Element>> {
        // The generated wrapper converts a successful null result into an
        // error. Distinguish end-of-list from a real HRESULT failure so a
        // failed traversal can never be interpreted as controlGone.
        let vt = self.walker.vtable();
        let step = if first {
            vt.GetFirstChildElement
        } else {
            vt.GetNextSiblingElement
        };
        let mut ptr = std::ptr::null_mut();
        unsafe {
            step(self.walker.as_raw(), node.as_raw(), &mut ptr)
                .ok()
                .context("UIA tree incomplete; inspect again")?;
            // A non-null out interface transfers one owned COM reference.
            Ok((!ptr.is_null()).then(|| Element::from_raw(ptr)))
        }
    }
}
impl Provider for View<'_> {
    type Node = Element;
    fn live(&self) -> Result<()> {
        self.desktop.live()
    }
    fn password(&self, node: &Element) -> Result<bool> {
        unsafe { node.CurrentIsPassword() }
            .map(|v| v.as_bool())
            .context("Unknown UIA protection state")
    }
    fn item(&self, node: &Element, depth: u8, filter: Option<&Selector>) -> Result<Option<Item>> {
        read_item(
            node,
            &self.window,
            depth,
            filter.map(|s| (s, &self.virtualized)),
        )
        .context("Cannot read UIA control. Inspect again.")
    }
    fn virtualization_possible(&self) -> bool {
        self.virtualized.get()
    }
    fn first_child(&self, node: &Element) -> Result<Option<Element>> {
        // Properties can change during a slow provider call. Don't descend
        // through a newly protected node or treat it as confirmed absence.
        ensure!(
            !self.password(node)?,
            "UIA protection changed. Inspect again."
        );
        self.navigate(node, true)
    }
    fn next_sibling(&self, node: &Element) -> Result<Option<Element>> {
        self.navigate(node, false)
    }
}

pub(super) fn boolean(
    node: &Element,
    property: UIA_PROPERTY_ID,
) -> windows_core::Result<Option<bool>> {
    let value = unsafe { node.GetCurrentPropertyValueEx(property, true)? };
    // Ignore unsupported properties, not their default (often false) state.
    (value.vt() == VT_BOOL)
        .then(|| bool::try_from(&value))
        .transpose()
}

// Check the container before filtering out its label. Never scroll, realize
// items, or query a protected subtree to make a read-only search exhaustive.
fn may_virtualize(node: &Element, role: &str) -> bool {
    let collection = matches!(
        role,
        "ControlType.List" | "ControlType.Tree" | "ControlType.DataGrid" | "ControlType.Table"
    );
    if !collection && !matches!(role, "ControlType.Pane" | "ControlType.Custom") {
        return false;
    }
    if boolean(node, UIA_IsItemContainerPatternAvailablePropertyId)
        .map_or(true, |v| v == Some(true))
    {
        return true;
    }
    // Do not infer exhaustiveness from an absent ScrollPattern. Some
    // containers expose children only while they are in the viewport.
    collection
        && [
            UIA_ScrollVerticallyScrollablePropertyId,
            UIA_ScrollHorizontallyScrollablePropertyId,
        ]
        .into_iter()
        .any(|property| !matches!(boolean(node, property), Ok(Some(false))))
}

fn read_item(
    node: &Element,
    window: &str,
    depth: u8,
    filter: Option<(&Selector, &Cell<bool>)>,
) -> windows_core::Result<Option<Item>> {
    // Both the walker and the final pattern check require a confirmed
    // non-password node before any metadata (including its name) is read.
    unsafe {
        let role = focus::role(node.CurrentControlType()?.0);
        let automation_id = node.CurrentAutomationId()?.to_string();
        let name = node.CurrentName()?.to_string();
        if let Some((selector, virtualized)) = filter {
            if !virtualized.get() && selector.check_collections && may_virtualize(node, &role) {
                virtualized.set(true);
            }
            if !selector.matches(&role, &automation_id, &name) {
                return Ok(None);
            }
        }
        let mut item = Item {
            depth,
            role,
            name,
            automation_id,
            enabled: node.CurrentIsEnabled()?.as_bool(),
            focused: node.CurrentHasKeyboardFocus()?.as_bool(),
            focusable: node.CurrentIsKeyboardFocusable()?.as_bool(),
            ..Item::default()
        };
        if !node.CurrentIsOffscreen()?.as_bool() {
            let r = node.CurrentBoundingRectangle()?;
            item.bounds = super::rect(RECT {
                left: r.left,
                top: r.top,
                right: r.right,
                bottom: r.bottom,
            });
        }
        if boolean(node, UIA_IsInvokePatternAvailablePropertyId)? == Some(true) {
            item.operations.push(Operation::Invoke);
        }
        if boolean(node, UIA_IsTogglePatternAvailablePropertyId)? == Some(true) {
            item.operations.push(Operation::Toggle);
            let state = node.GetCurrentPropertyValueEx(UIA_ToggleToggleStatePropertyId, true)?;
            if state.vt() == VT_I4 {
                item.toggle = match i32::try_from(&state)? {
                    0 => Some(Toggle::Off),
                    1 => Some(Toggle::On),
                    2 => Some(Toggle::Indeterminate),
                    _ => None,
                };
            }
        }
        if boolean(node, UIA_IsSelectionItemPatternAvailablePropertyId)? == Some(true) {
            item.operations.push(Operation::Select);
            item.selected = boolean(node, UIA_SelectionItemIsSelectedPropertyId)?;
        }
        if boolean(node, UIA_IsExpandCollapsePatternAvailablePropertyId)? == Some(true) {
            let state = node
                .GetCurrentPropertyValueEx(UIA_ExpandCollapseExpandCollapseStatePropertyId, true)?;
            if state.vt() == VT_I4 {
                match i32::try_from(&state)? {
                    0 => item.operations.push(Operation::Expand),
                    1 => item.operations.push(Operation::Collapse),
                    _ => (),
                }
            }
        }
        if item.actionable()
            && let Ok(runtime) = focus::runtime_id(node)
        {
            item.bind(
                window,
                node.CurrentProcessId()?,
                &runtime,
                &node.CurrentClassName()?.to_string(),
            );
        }
        Ok(Some(item))
    }
}

// A separate identity-only walk: no names, values or action patterns. Use
// the inspection budget and stop at a protected or ambiguous subtree.
fn selected_tab(view: &View<'_>, root: &Element, pid: u32) -> Result<Option<String>> {
    use crate::controls::{INSPECT_DEPTH, INSPECT_NODES};
    let mut pending = vec![(root.clone(), 0)];
    let mut visited = 0;
    let mut selected = None;
    while let Some((node, depth)) = pending.pop() {
        view.live()?;
        visited += 1;
        ensure!(
            visited <= INSPECT_NODES && depth <= INSPECT_DEPTH && !view.password(&node)?,
            "Incomplete tab identity scan"
        );
        if unsafe { node.CurrentControlType()? } == UIA_TabItemControlTypeId
            && boolean(&node, UIA_SelectionItemIsSelectedPropertyId)?
                .context("Unknown tab state")?
        {
            ensure!(
                selected.is_none()
                    && unsafe {
                        node.CurrentProcessId()? as u32 == pid
                            && node.CurrentIsEnabled()?.as_bool()
                            && !node.CurrentIsOffscreen()?.as_bool()
                    },
                "Ambiguous or unavailable tab"
            );
            selected = Some(focus::runtime_id(&node)?);
        }
        if depth > 0
            && let Some(next) = view.next_sibling(&node)?
        {
            pending.push((next, depth));
        }
        if let Some(child) = view.first_child(&node)? {
            pending.push((child, depth + 1));
        }
    }
    Ok(selected)
}

// Missing/ambiguous capabilities retain strict title checks. On a later
// step they cannot satisfy an existing pin. Recheck even after a failed walk.
pub(super) fn document_tab(d: &Desktop, target: &focus::Focus) -> Result<Option<String>> {
    let (root, child) = target.handles;
    let pid = target.window.pid;
    if root == child
        || target.window.owner.is_some()
        || !target.has_runtime_id
        || !target
            .element
            .as_ref()
            .is_some_and(|e| e["role"] == "ControlType.Document" && e["pid"] == pid)
        || !super::editor::available(target)
        || !target.writable(true)
        || super::process(child) != Some(pid)
    {
        return Ok(None);
    }
    let selected = Root::open(&target.window.id).and_then(|frame| {
        ensure!(frame.process as u32 == pid, "Window process changed");
        let selected = selected_tab(&frame.view(d)?, &frame.element, pid)?;
        ensure!(frame.check()? == target.window, "Window changed");
        Ok(selected)
    });
    d.live()?;
    target.recheck_document()?;
    Ok(selected.ok().flatten())
}

// Check the complete control-view ancestry before reading any metadata
// from a focused fallback beyond the traversal budget.
fn focused_match(root: &Root, view: &View<'_>, filter: &Selector) -> Result<Option<Item>> {
    let element = unsafe { root.api.GetFocusedElement()? };
    let mut current = element.clone();
    for depth in 0..=32 {
        view.live()?;
        if view.password(&current)? {
            return Ok(None);
        }
        if unsafe { root.api.CompareElements(&root.element, &current)? }.as_bool() {
            if view.password(&element)? {
                return Ok(None);
            }
            return view.item(&element, depth, Some(filter));
        }
        current = unsafe { view.walker.GetParentElement(&current)? };
    }
    Ok(None)
}

pub(super) fn inspect(d: &Desktop, guard: &Window, filter: Option<&Selector>) -> Result<Value> {
    check_window(Some(guard))?;
    let root = Root::open(&guard.id)?;
    let view = root.view(d)?;
    let mut tree = Tree::inspect(&view, &root.element, filter)?;
    if tree.needs_focus()
        && let Some(filter) = filter
        && let Ok(Some(item)) = focused_match(&root, &view, filter)
    {
        tree.add_focus(item, filter);
    }
    d.live()?;
    root.check()?;
    check_window(Some(guard))?;
    Ok(serde_json::to_value(tree)?)
}

enum Pattern {
    Invoke(IUIAutomationInvokePattern),
    Toggle(IUIAutomationTogglePattern),
    Select(IUIAutomationSelectionItemPattern),
    Expand(IUIAutomationExpandCollapsePattern),
    Collapse(IUIAutomationExpandCollapsePattern),
}
impl Pattern {
    fn get(node: &Element, op: Operation) -> windows_core::Result<Self> {
        unsafe {
            match op {
                Operation::Invoke => node
                    .GetCurrentPatternAs(UIA_InvokePatternId)
                    .map(Self::Invoke),
                Operation::Toggle => node
                    .GetCurrentPatternAs(UIA_TogglePatternId)
                    .map(Self::Toggle),
                Operation::Select => node
                    .GetCurrentPatternAs(UIA_SelectionItemPatternId)
                    .map(Self::Select),
                Operation::Expand => node
                    .GetCurrentPatternAs(UIA_ExpandCollapsePatternId)
                    .map(Self::Expand),
                Operation::Collapse => node
                    .GetCurrentPatternAs(UIA_ExpandCollapsePatternId)
                    .map(Self::Collapse),
            }
        }
    }
    fn dispatch(self) -> windows_core::Result<()> {
        unsafe {
            match self {
                Self::Invoke(p) => p.Invoke(),
                Self::Toggle(p) => p.Toggle(),
                Self::Select(p) => p.Select(),
                Self::Expand(p) => p.Expand(),
                Self::Collapse(p) => p.Collapse(),
            }
        }
    }
}

pub(super) fn act(d: &Desktop, guard: &Window, wanted: &str, op: Operation) -> Result<Value> {
    check_window(Some(guard))?;
    let root = Root::open(&guard.id)?;
    ensure!(
        unsafe { IsWindowEnabled(root.hwnd) } != 0,
        "UIA window is disabled"
    );
    let target = root.read(d, None, Some(wanted))?.target()?;
    d.live()?;
    const CHANGED: &str = "UIA element changed. Inspect again.";
    let unprotected = || unsafe { target.CurrentIsPassword() }.is_ok_and(|v| !v.as_bool());
    ensure!(unprotected(), CHANGED);
    let pattern = Pattern::get(&target, op).context("Unsupported UIA pattern. Inspect again.")?;
    root.check()?;
    ensure!(unprotected(), CHANGED);
    let b = read_item(&target, &guard.id, 0, None)
        .context(CHANGED)?
        .context(CHANGED)?
        .verify(wanted, op)?;
    check_window(Some(guard))?;
    // No hit test: the provider receives the operation, not the covering
    // window. Still require a live control inside the named, enabled root.
    let (x, y) = crate::controls::center(b)?;
    ensure!(
        crate::plan::contains(&[guard.bounds], x, y)
            && unsafe { IsWindowEnabled(root.hwnd) } != 0
            && unprotected(),
        CHANGED
    );
    d.live()?;
    pattern
        .dispatch()
        .context("UIA operation not confirmed. Inspect before retrying.")?;
    Ok(json!({"sent":true}))
}
