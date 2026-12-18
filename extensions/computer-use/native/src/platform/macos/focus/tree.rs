use super::*;
use crate::{
    controls::{Item, Operation, Provider, Selector, Tree, center},
    protocol::{Action, Request},
};
use objc2_core_foundation::{CFArray, CFNumber};
use serde_json::{Value, json};
use std::rc::Rc;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXUIElementCopyActionNames(element: &CFType, out: *mut *mut CFArray) -> i32;
    fn AXUIElementIsAttributeSettable(element: &CFType, key: &CFString, out: *mut bool) -> i32;
}
pub(super) fn settable(el: &CFType, key: &str) -> bool {
    let mut yes = false;
    unsafe { AXUIElementIsAttributeSettable(el, &CFString::from_str(key), &mut yes) == 0 && yes }
}
fn can_press(el: &CFType) -> bool {
    let mut ptr = null_mut();
    if unsafe { AXUIElementCopyActionNames(el, &mut ptr) } != 0 {
        return false;
    }
    let Some(ptr) = NonNull::new(ptr) else {
        return false;
    };
    let names: CFRetained<CFArray<CFType>> =
        unsafe { CFRetained::cast_unchecked(CFRetained::from_raw(ptr)) };
    names.iter().take(64).any(|v| {
        v.downcast_ref::<CFString>()
            .is_some_and(|s| s.to_string() == "AXPress")
    })
}
#[derive(Clone)]
struct Node {
    siblings: Rc<Vec<CFRetained<CFType>>>,
    index: usize,
    parent: String,
}
impl Node {
    fn el(&self) -> &CFType {
        &self.siblings[self.index]
    }
    fn path(&self) -> String {
        format!("{}/{}", self.parent, self.index)
    }
}
struct View<'a> {
    d: &'a Desktop<'a>,
    window: &'a Window,
    pid: i32,
}
impl Provider for View<'_> {
    type Node = Node;
    fn live(&self) -> Result<()> {
        self.d.live()
    }
    fn password(&self, n: &Node) -> Result<bool> {
        let el = n.el();
        let mut pid = 0;
        ensure!(
            unsafe { AXUIElementGetPid(el, &mut pid) } == 0 && pid == self.pid,
            "Different AX process"
        );
        let role = string(el, "AXRole")?.context("Missing AX role")?;
        if matches!(role.as_str(), "" | "AXUnknown" | "AXSecureTextField") {
            return Ok(true);
        }
        // A missing subrole on a static group/button is normal. Input
        // controls must positively establish that they are not secure.
        match string(el, "AXSubrole") {
            Ok(v) => Ok(v
                .as_deref()
                .is_some_and(|s| matches!(s, "AXSecureTextField" | "AXUnknown" | ""))),
            Err(e)
                if e.is::<Unsupported>()
                    && matches!(
                        role.as_str(),
                        "AXWindow"
                            | "AXGroup"
                            | "AXButton"
                            | "AXCheckBox"
                            | "AXRadioButton"
                            | "AXStaticText"
                            | "AXScrollArea"
                            | "AXRow"
                            | "AXList"
                            | "AXToolbar"
                            | "AXTabGroup"
                            | "AXMenuItem"
                            | "AXTable"
                            | "AXOutline"
                            | "AXSplitGroup"
                    ) =>
            {
                Ok(false)
            }
            Err(e) => Err(e),
        }
    }
    fn item(&self, n: &Node, depth: u8, _: Option<&Selector>) -> Result<Option<Item>> {
        let el = n.el();
        let mut item = Item {
            depth,
            role: string(el, "AXRole")?.context("No AX role")?,
            name: string(el, "AXTitle").ok().flatten().unwrap_or_default(),
            automation_id: string(el, "AXIdentifier")
                .ok()
                .flatten()
                .unwrap_or_default(),
            bounds: bounds(el),
            enabled: flag(el, "AXEnabled") == Some(true),
            focused: flag(el, "AXFocused") == Some(true),
            focusable: settable(el, "AXFocused"),
            ..Item::default()
        };
        item.selected = flag(el, "AXSelected");
        if item.selected.is_some() && settable(el, "AXSelected") {
            item.operations.push(Operation::Select)
        }
        if let Some(expanded) = flag(el, "AXExpanded")
            && settable(el, "AXExpanded")
        {
            item.operations.push(if expanded {
                Operation::Collapse
            } else {
                Operation::Expand
            });
        }
        if item.enabled && can_press(el) {
            if item.role == "AXCheckBox" {
                // Only checkbox state, never request text-field AXValue.
                if let Ok(Some(v)) = attribute(el, "AXValue")
                    && let Some(value) = v.downcast_ref::<CFNumber>().and_then(|n| n.as_i32())
                {
                    use crate::controls::Toggle;
                    item.toggle = Some(match value {
                        0 => Toggle::Off,
                        1 => Toggle::On,
                        _ => Toggle::Indeterminate,
                    });
                    item.operations.push(Operation::Toggle);
                }
            } else {
                item.operations.push(Operation::Invoke)
            }
        }
        item.bind_provider(
            "ax",
            &self.window.id,
            self.pid,
            &n.path(),
            &format!("{:?}", item.bounds),
        );
        Ok(Some(item))
    }
    fn first_child(&self, n: &Node) -> Result<Option<Node>> {
        ensure!(!self.password(n)?, "AX protection changed");
        let children = array(n.el(), "AXChildren")?;
        Ok((!children.is_empty()).then(|| Node {
            siblings: Rc::new(children),
            index: 0,
            parent: n.path(),
        }))
    }
    fn next_sibling(&self, n: &Node) -> Result<Option<Node>> {
        Ok((n.index + 1 < n.siblings.len()).then(|| Node {
            index: n.index + 1,
            ..n.clone()
        }))
    }
}
pub(in crate::platform) fn controls(d: &Desktop, req: &Request) -> Result<Value> {
    let w = req.guard.as_ref().context("Select an AX window")?;
    let (pid, el) = window::resolve(w, false)?;
    let root = Node {
        siblings: Rc::new(vec![el]),
        index: 0,
        parent: String::new(),
    };
    let view = View { d, window: w, pid };
    let Action::Uia { element, operation } = &req.action else {
        let tree = Tree::inspect(&view, &root, req.control.as_ref())?;
        super::super::check_window(Some(w), None)?;
        return Ok(serde_json::to_value(tree)?);
    };
    let n = Tree::read(&view, &root, None, Some(element))?.target()?;
    let area = view.recheck(&n, element, *operation)?;
    let (x, y) = center(area)?;
    ensure!(
        crate::plan::contains(&[w.bounds], x, y)
            && CFEqual(Some(root.el()), Some(&*child(n.el(), "AXWindow")?))
            && flag(n.el(), "AXHidden") != Some(true),
        "AX window or control changed"
    );
    super::super::check_window(Some(w), None)?;
    ensure!(!view.password(&n)?, "Protected control");
    d.live()?;
    match operation {
        Operation::Invoke | Operation::Toggle => perform(n.el(), "AXPress")?,
        Operation::Select => set(n.el(), "AXSelected", boolean(true)?)?,
        Operation::Expand | Operation::Collapse => set(
            n.el(),
            "AXExpanded",
            boolean(*operation == Operation::Expand)?,
        )?,
    }
    Ok(json!({"sent":true}))
}
