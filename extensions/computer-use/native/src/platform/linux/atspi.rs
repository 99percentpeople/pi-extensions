//! Only the logged-in user's local accessibility bus. Resolve a managed X
//! window by owner PID and top-level identity before traversing controls.
use super::*;
use crate::controls::{Item, Operation, Provider, Selector, Toggle, Tree, center};
use atspi_common::{Role, State, StateSet};
use std::{
    rc::Rc,
    time::{Duration, Instant},
};
use zbus::{
    blocking::{Connection as Bus, Proxy, connection::Builder},
    zvariant::OwnedObjectPath,
};

const ACCESS: &str = "org.a11y.atspi.Accessible";
const COMPONENT: &str = "org.a11y.atspi.Component";
const ACTION: &str = "org.a11y.atspi.Action";
const TEXT: &str = "org.a11y.atspi.Text";
const EDIT: &str = "org.a11y.atspi.EditableText";
const ROOT: &str = "/org/a11y/atspi/accessible/root";
type Ref = (String, OwnedObjectPath);
fn bus(timeout: Duration) -> Result<Bus> {
    let address = if let Ok(address) = env::var("AT_SPI_BUS_ADDRESS") {
        address
    } else {
        let session = Builder::session()?.method_timeout(timeout).build()?;
        let proxy = Proxy::new(&session, "org.a11y.Bus", "/org/a11y/bus", "org.a11y.Bus")?;
        proxy.call::<_, _, String>("GetAddress", &())?
    };
    ensure!(
        address.starts_with("unix:") && !address.contains(';'),
        "Non-local accessibility bus"
    );
    Ok(Builder::address(address.as_str())?
        .method_timeout(timeout)
        .build()?)
}
#[derive(Clone)]
struct Node {
    siblings: Rc<Vec<Ref>>,
    index: usize,
}
impl Node {
    fn id(&self) -> &Ref {
        &self.siblings[self.index]
    }
    fn first(items: Vec<Ref>) -> Option<Self> {
        (!items.is_empty()).then(|| Self {
            siblings: Rc::new(items),
            index: 0,
        })
    }
}
struct View<'a> {
    d: &'a Desktop<'a>,
    w: &'a Window,
    bus: Bus,
    pid: i32,
    sender: String,
    deadline: Instant,
}
fn extent(p: Proxy) -> Result<Rect> {
    let (x, y, width, height): (i32, i32, i32, i32) = p.call("GetExtents", &(0u32,))?;
    ensure!(width > 0 && height > 0, "No accessible bounds");
    Ok(Rect {
        x: x.try_into()?,
        y: y.try_into()?,
        width: width.try_into()?,
        height: height.try_into()?,
    })
}
impl<'a> View<'a> {
    fn open(d: &'a Desktop, w: &'a Window, budget: Duration) -> Result<(Self, Node)> {
        let deadline = Instant::now() + budget;
        d.check_window(Some(w))?;
        let props = d.property(
            window_id(w)?,
            d.atom(b"_NET_WM_PID")?,
            AtomEnum::CARDINAL,
            1,
        )?;
        let pid = *props
            .first()
            .context("Window does not expose a process ID")?;
        ensure!(pid > 0 && pid <= i32::MAX as u32, "Invalid process ID");
        let bus = bus(budget.min(Duration::from_secs(2)))
            .context("AT-SPI unavailable. Use an accessible X11 session.")?;
        let registry = Proxy::new(&bus, "org.a11y.atspi.Registry", ROOT, ACCESS)?;
        let apps: Vec<Ref> = registry
            .call("GetChildren", &())
            .context("Cannot list AT-SPI applications")?;
        ensure!(apps.len() <= 256, "Too many accessible applications");
        let dbus = Proxy::new(
            &bus,
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
        )?;
        let mut found = None;
        for (name, path) in apps {
            d.live()?;
            ensure!(Instant::now() < deadline, "AT-SPI timed out");
            if !name.starts_with(':')
                || dbus
                    .call::<_, _, u32>("GetConnectionUnixProcessID", &(&name,))
                    .ok()
                    != Some(pid)
            {
                continue;
            }
            let app = Proxy::new(&bus, name.as_str(), path.as_str(), ACCESS)?;
            let wins: Vec<Ref> = app.call("GetChildren", &())?;
            ensure!(wins.len() <= 150, "Too many accessible windows");
            for (sender, child) in wins {
                ensure!(Instant::now() < deadline, "AT-SPI timed out");
                if sender != name {
                    continue;
                }
                let acc = Proxy::new(&bus, name.as_str(), child.as_str(), ACCESS)?;
                let role = Role::try_from(acc.call::<_, _, u32>("GetRole", &())?)?;
                if !matches!(role, Role::Frame | Role::Dialog | Role::Window) {
                    continue;
                }
                let Ok(area) = extent(Proxy::new(&bus, name.as_str(), child.as_str(), COMPONENT)?)
                else {
                    continue;
                };
                // Some toolkits report the WM frame rather than the client.
                let b = w.bounds;
                if area != b
                    && !(area.x.abs_diff(b.x) <= 16
                        && area.y.abs_diff(b.y) <= 64
                        && area.width.abs_diff(b.width) <= 32
                        && area.height.abs_diff(b.height) <= 96
                        && acc.get_property::<String>("Name")? == w.title)
                {
                    continue;
                }
                ensure!(found.is_none(), "Ambiguous AT-SPI window");
                drop(acc);
                found = Some((sender, child));
            }
        }
        drop((registry, dbus));
        let root =
            found.context("No matching AT-SPI window. Enable accessibility in the application.")?;
        Ok((
            Self {
                d,
                w,
                pid: pid as i32,
                sender: root.0.clone(),
                bus,
                deadline,
            },
            Node::first(vec![root]).unwrap(),
        ))
    }
    fn proxy<'b>(&'b self, n: &'b Node, interface: &'static str) -> Result<Proxy<'b>> {
        let (name, path) = n.id();
        ensure!(name == &self.sender, "Foreign AT-SPI child");
        Ok(Proxy::new(
            &self.bus,
            name.as_str(),
            path.as_str(),
            interface,
        )?)
    }
    fn role(&self, n: &Node) -> Result<Role> {
        Ok(Role::try_from(
            self.proxy(n, ACCESS)?.call::<_, _, u32>("GetRole", &())?,
        )?)
    }
    fn state(&self, n: &Node) -> Result<StateSet> {
        Ok(self.proxy(n, ACCESS)?.call("GetState", &())?)
    }
    fn actions(&self, n: &Node, state: StateSet) -> Result<Vec<(Operation, i32)>> {
        let p = self.proxy(n, ACTION)?;
        let actions: Vec<(String, String, String)> = p.call("GetActions", &())?;
        let role = self.role(n)?;
        let checkable = state.contains(State::Checkable)
            || matches!(
                role,
                Role::CheckBox | Role::ToggleButton | Role::RadioButton
            );
        let mut ops = vec![];
        for (i, _) in actions.iter().take(32).enumerate() {
            // GetActions can return localized labels. GetName is the
            // untranslated action identifier; never dispatch a supplied name.
            let name: String = p.call("GetName", &(i as i32,))?;
            let op = match name.to_ascii_lowercase().as_str() {
                "click" | "press" | "activate" if checkable => Operation::Toggle,
                "click" | "press" | "activate" => Operation::Invoke,
                "toggle" => Operation::Toggle,
                "select" if state.contains(State::Selectable) => Operation::Select,
                "expand" if !state.contains(State::Expanded) => Operation::Expand,
                "collapse" if state.contains(State::Expanded) => Operation::Collapse,
                "expand or collapse" if state.contains(State::Expandable) => {
                    if state.contains(State::Expanded) {
                        Operation::Collapse
                    } else {
                        Operation::Expand
                    }
                }
                _ => continue,
            };
            if !ops.iter().any(|(kind, _)| *kind == op) {
                ops.push((op, i as i32));
            }
        }
        Ok(ops)
    }
    fn focused(
        &self,
        n: &Node,
        depth: u8,
        left: &mut usize,
        found: &mut Option<Node>,
    ) -> Result<()> {
        self.live()?;
        ensure!(
            depth < 32 && *left > 0,
            "Cannot verify focused AT-SPI control"
        );
        *left -= 1;
        if self.password(n)? {
            return Ok(());
        }
        let s = self.state(n)?;
        if s.contains(State::Focused) && s.contains(State::Editable) {
            ensure!(found.is_none(), "Ambiguous editable focus");
            *found = Some(n.clone());
            return Ok(());
        }
        let mut child = self.first_child(n)?;
        while let Some(n) = child {
            self.focused(&n, depth + 1, left, found)?;
            child = self.next_sibling(&n)?;
        }
        Ok(())
    }
    fn field(self, root: &Node) -> Result<Option<Editable<'a>>> {
        let mut found = None;
        self.focused(root, 0, &mut 512, &mut found)?;
        let Some(node) = found else {
            return Ok(None);
        };
        self.editable(&node)?;
        Ok(Some(Editable(self, node)))
    }
    fn editable(&self, n: &Node) -> Result<()> {
        self.d.live()?;
        let s = self.state(n)?;
        ensure!(
            matches!(
                self.role(n)?,
                Role::Entry | Role::Text | Role::ComboBox | Role::SpinButton
            ) && s.contains(State::Focused)
                && s.contains(State::Editable)
                && s.contains(State::Enabled)
                && !s.contains(State::ReadOnly)
                && !s.contains(State::Defunct)
                && self.d.focus()?.0.id == self.w.id,
            "Focus changed or cannot confirm a non-password editable field"
        );
        self.d.live()
    }
}
impl Provider for View<'_> {
    type Node = Node;
    fn live(&self) -> Result<()> {
        ensure!(Instant::now() < self.deadline, "AT-SPI timed out");
        self.d.live()
    }
    fn password(&self, n: &Node) -> Result<bool> {
        Ok(matches!(
            self.role(n)?,
            Role::PasswordText | Role::Invalid | Role::Unknown
        ))
    }
    fn item(&self, n: &Node, depth: u8, _: Option<&Selector>) -> Result<Option<Item>> {
        let role = self.role(n)?;
        let state = self.state(n)?;
        let acc = self.proxy(n, ACCESS)?;
        let interfaces: Vec<String> = acc.call("GetInterfaces", &())?;
        let supports = |kind: &str| interfaces.iter().any(|v| v == kind);
        let mut item = Item {
            depth,
            role: format!("{role:?}"),
            name: acc.get_property("Name")?,
            automation_id: acc.get_property("AccessibleId").unwrap_or_default(),
            enabled: state.contains(State::Enabled) && !state.contains(State::Defunct),
            focused: state.contains(State::Focused),
            focusable: state.contains(State::Focusable),
            ..Item::default()
        };
        if supports(COMPONENT) && state.contains(State::Showing) {
            item.bounds = extent(self.proxy(n, COMPONENT)?).ok();
        }
        if state.contains(State::Selectable) {
            item.selected = Some(state.contains(State::Selected))
        }
        if state.contains(State::Checkable)
            || matches!(
                role,
                Role::CheckBox | Role::ToggleButton | Role::RadioButton
            )
        {
            item.toggle = Some(if state.contains(State::Indeterminate) {
                Toggle::Indeterminate
            } else if state.contains(State::Checked) || state.contains(State::Pressed) {
                Toggle::On
            } else {
                Toggle::Off
            });
        }
        if supports(ACTION) && item.enabled && item.bounds.is_some() {
            let ops = self.actions(n, state)?;
            item.operations = ops.iter().map(|(op, _)| *op).collect();
            item.bind_provider(
                "atspi",
                &self.w.id,
                self.pid,
                &format!("{}:{}", self.sender, n.id().1),
                &format!("{:?}{ops:?}", item.bounds),
            );
        }
        Ok(Some(item))
    }
    fn first_child(&self, n: &Node) -> Result<Option<Node>> {
        ensure!(!self.password(n)?, "Protected node");
        let acc = self.proxy(n, ACCESS)?;
        let count: i32 = acc.get_property("ChildCount")?;
        ensure!(
            (0..=4096).contains(&count),
            "Invalid or oversized AT-SPI subtree"
        );
        if count == 0 {
            return Ok(None);
        }
        let items: Vec<Ref> = acc.call("GetChildren", &())?;
        ensure!(items.len() == count as usize, "AT-SPI tree changed");
        Ok(Node::first(items))
    }
    fn next_sibling(&self, n: &Node) -> Result<Option<Node>> {
        Ok((n.index + 1 < n.siblings.len()).then(|| Node {
            index: n.index + 1,
            ..n.clone()
        }))
    }
}

pub(super) struct Editable<'a>(View<'a>, Node);
impl Editable<'_> {
    // The same X focus window commonly hosts multiple application fields.
    // Bind the AT-SPI sender and object path as well, including across chunks.
    pub(super) fn identity(&self, base: &str) -> String {
        use sha2::{Digest, Sha256};
        let (sender, path) = self.1.id();
        let id = Sha256::digest(format!("{sender}:{path}"));
        format!("{base}:atspi:{:.24}", format!("{id:x}"))
    }
    pub(super) fn native_insert(&self) -> Result<bool> {
        let interfaces: Vec<String> = self.0.proxy(&self.1, ACCESS)?.call("GetInterfaces", &())?;
        Ok(interfaces.iter().any(|v| v == EDIT)
            && self
                .0
                .proxy(&self.1, TEXT)?
                .call::<_, _, i32>("GetNSelections", &())?
                == 0)
    }
    pub(super) fn check(&self) -> Result<()> {
        self.0.editable(&self.1)
    }
}
impl Desktop<'_> {
    pub(super) fn check_editable<'a>(&'a self, w: &'a Window) -> Result<Editable<'a>> {
        let (view, root) = View::open(self, w, Duration::from_secs(12))?;
        view.field(&root)?
            .context("Cannot confirm non-password editable focus with AT-SPI")
    }

    // Chromium can expose hundreds of nodes under a single X focus window.
    // Search once, then recheck that exact object rather than doing a second
    // traversal or treating a timed-out search as a window-only identity.
    pub(super) fn focus_hint(&self, w: &Window, base: &str) -> Result<crate::receiver::Hint> {
        let mut focus_id = base.to_owned();
        let budget = Duration::from_millis(1500);
        let start = Instant::now();
        if let Ok((view, root)) = View::open(self, w, budget)
            && let Some(field) = view.field(&root)?
        {
            std::thread::sleep(Duration::from_millis(30));
            field.check()?;
            focus_id = field.identity(base);
        }
        let (current, id) = self.focus()?;
        ensure!(
            start.elapsed() < budget && current == *w && id == base,
            "Focus changed or lookup timed out"
        );
        Ok(crate::receiver::Hint {
            window: w.id.clone(),
            focus_id,
            role: None,
        })
    }
    pub(super) fn insert(&self, text: &str, id: &str, verify: bool) -> Result<Value> {
        crate::protocol::check_text(text, false)?;
        let (w, focus) = self.focus()?;
        let field = self.check_editable(&w)?;
        ensure!(
            field.identity(&focus) == id,
            "Focus changed. Run focus again."
        );
        let Editable(view, n) = field;
        let field = view.proxy(&n, TEXT)?;
        let pos: i32 = field.get_property("CaretOffset")?;
        let end = pos
            .checked_add(text.chars().count() as i32)
            .context("Invalid caret offset")?;
        ensure!(
            pos >= 0 && field.call::<_, _, i32>("GetNSelections", &())? == 0,
            "Native AT-SPI insertion needs a collapsed selection"
        );
        let edit = view.proxy(&n, EDIT)?;
        ensure!(
            field.get_property::<i32>("CaretOffset")? == pos
                && field.call::<_, _, i32>("GetNSelections", &())? == 0,
            "Selection changed. Observe again."
        );
        view.editable(&n)?;
        // ATK InsertText consumes UTF-8 bytes. Text offsets and GetText
        // ranges, in contrast, are in Unicode characters.
        ensure!(
            edit.call::<_, _, bool>("InsertText", &(pos, text, text.len() as i32))
                .unwrap_or(false),
            "Insertion not confirmed. Observe before retrying."
        );
        if verify {
            view.editable(&n)
                .context("Insertion sent; focus changed. Observe before retrying.")?;
            ensure!(
                field
                    .call::<_, _, String>("GetText", &(pos, end))
                    .is_ok_and(|v| v == text),
                "Text sent but verification failed. Observe before retrying."
            );
        }
        Ok(json!({"sent":true,"typeMethod":"insertText","verified":verify}))
    }
    pub(super) fn controls(&self, req: &Request) -> Result<Value> {
        let w = req.guard.as_ref().context("Select an X11 window")?;
        let (view, root) = View::open(self, w, Duration::from_secs(12))?;
        let Action::Uia { element, operation } = &req.action else {
            let tree = Tree::inspect(&view, &root, req.control.as_ref())?;
            self.check_window(Some(w))?;
            return Ok(serde_json::to_value(tree)?);
        };
        let n = Tree::read(&view, &root, None, Some(element))?.target()?;
        let area = view.recheck(&n, element, *operation)?;
        let index = view
            .actions(&n, view.state(&n)?)?
            .into_iter()
            .find(|(op, _)| op == operation)
            .context("Action changed")?
            .1;
        let (x, y) = center(area)?;
        self.check_window(Some(w))?;
        ensure!(
            crate::plan::contains(&[w.bounds], x, y) && !view.password(&n)?,
            "AT-SPI control changed or protected"
        );
        let action = view.proxy(&n, ACTION)?;
        view.live()?;
        ensure!(
            action
                .call::<_, _, bool>("DoAction", &(index,))
                .unwrap_or(false),
            "Action not confirmed. Observe before retrying."
        );
        Ok(json!({"sent":true}))
    }
}
