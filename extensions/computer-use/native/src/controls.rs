//! Shared accessibility policy and snapshot identity. Keep provider calls behind a small interface
//! so the exact traversal and pre-input checks can be tested without a desktop.
use crate::protocol::Rect;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt::Write;

pub const INSPECT_DEPTH: u8 = 15;
pub const INSPECT_NODES: usize = 200;

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Operation {
    Invoke,
    Toggle,
    Select,
    Expand,
    Collapse,
}
impl Operation {
    fn name(self) -> &'static str {
        match self {
            Self::Invoke => "invoke",
            Self::Toggle => "toggle",
            Self::Select => "select",
            Self::Expand => "expand",
            Self::Collapse => "collapse",
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq)]
pub enum Toggle {
    Off,
    On,
    Indeterminate,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Selector {
    name: Option<String>,
    automation_id: Option<String>,
    role: Option<String>,
    enabled: Option<bool>,
    selected: Option<bool>,
    toggle: Option<Toggle>,
    #[cfg(windows)]
    #[serde(default)]
    pub check_collections: bool,
}
impl Selector {
    #[cfg(any(windows, test))]
    pub fn validate(&self, state: bool) -> Result<()> {
        ensure!(
            (self.name.is_some() || self.automation_id.is_some())
                && [&self.name, &self.automation_id]
                    .into_iter()
                    .flatten()
                    .all(|s| !s.trim().is_empty() && s.encode_utf16().count() <= 160)
                && self.role.as_ref().is_none_or(|role| role
                    .strip_prefix("ControlType.")
                    .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphabetic()))),
            "Invalid UIA control selector"
        );
        ensure!(
            state == (self.enabled.is_some() || self.selected.is_some() || self.toggle.is_some()),
            "Only controlState requires enabled, selected or toggle"
        );
        Ok(())
    }
    // Compare complete provider strings, never the truncated display label.
    pub fn matches(&self, role: &str, id: &str, name: &str) -> bool {
        self.role.as_deref().is_none_or(|v| v == role)
            && self.automation_id.as_deref().is_none_or(|v| v == id)
            && self.name.as_deref().is_none_or(|v| v == name)
    }
    fn state(&self, item: &Item) -> bool {
        self.enabled.is_none_or(|v| v == item.enabled)
            && self.selected.is_none_or(|v| Some(v) == item.selected)
            && self.toggle.is_none_or(|v| Some(v) == item.toggle)
    }
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub depth: u8,
    pub role: String,
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub automation_id: String,
    pub enabled: bool,
    pub focused: bool,
    pub focusable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bounds: Option<Rect>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub toggle: Option<Toggle>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected: Option<bool>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub operations: Vec<Operation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub element: Option<String>,
}
impl Item {
    pub fn actionable(&self) -> bool {
        self.enabled
            && self.bounds.is_some()
            && !self.operations.is_empty()
            && (!self.operations.contains(&Operation::Toggle) || self.toggle.is_some())
            && (!self.operations.contains(&Operation::Select) || self.selected.is_some())
    }
    #[cfg(any(windows, test))]
    pub fn bind(&mut self, window: &str, pid: i32, runtime: &str, class: &str) {
        self.bind_provider("uia", window, pid, runtime, class);
    }
    pub fn bind_provider(
        &mut self,
        provider: &str,
        window: &str,
        pid: i32,
        runtime: &str,
        class: &str,
    ) {
        self.element = None;
        if !self.actionable() || pid <= 0 || runtime.is_empty() {
            return;
        }
        // DesktopNative.ElementRef: length-prefixed UTF-16LE, including empty
        // fields. PowerShell casts missing states to "" and booleans to title case.
        let ops = self
            .operations
            .iter()
            .map(|op| op.name())
            .collect::<Vec<_>>()
            .join(",");
        let toggle = match self.toggle {
            Some(Toggle::Off) => "Off",
            Some(Toggle::On) => "On",
            Some(Toggle::Indeterminate) => "Indeterminate",
            None => "",
        };
        let selected = self
            .selected
            .map_or("", |v| if v { "True" } else { "False" });
        let mut hash = Sha256::new();
        for field in [
            window,
            &pid.to_string(),
            runtime,
            &self.role,
            &self.automation_id,
            &self.name,
            class,
            &ops,
            toggle,
            selected,
        ] {
            let prefix = format!("{}:", field.encode_utf16().count());
            for unit in prefix.encode_utf16().chain(field.encode_utf16()) {
                hash.update(unit.to_le_bytes());
            }
        }
        let mut token = format!("{provider}:");
        for byte in &hash.finalize()[..12] {
            write!(token, "{byte:02x}").unwrap();
        }
        self.element = Some(token);
    }
    pub fn verify(&self, wanted: &str, operation: Operation) -> Result<Rect> {
        ensure!(
            self.actionable()
                && self.element.as_deref() == Some(wanted)
                && self.operations.contains(&operation),
            "UIA element changed. Inspect again."
        );
        self.bounds.context("Missing UIA control bounds")
    }
    fn for_display(mut self) -> Self {
        if self.element.is_none() {
            self.operations.clear();
        }
        let mut units = 0;
        if let Some((i, _)) = self.name.char_indices().find(|(_, c)| {
            units += c.len_utf16();
            units > 160
        }) {
            self.name.truncate(i);
        }
        if self.automation_id.encode_utf16().count() > 160 {
            self.automation_id.clear();
        }
        self
    }
}

pub fn center(area: Rect) -> Result<(i16, i16)> {
    Ok((
        i16::try_from(i32::from(area.x) + i32::from(area.width / 2))?,
        i16::try_from(i32::from(area.y) + i32::from(area.height / 2))?,
    ))
}

pub trait Provider {
    type Node: Clone;
    fn live(&self) -> Result<()>;
    fn password(&self, node: &Self::Node) -> Result<bool>;
    fn item(&self, node: &Self::Node, depth: u8, filter: Option<&Selector>)
    -> Result<Option<Item>>;
    fn first_child(&self, node: &Self::Node) -> Result<Option<Self::Node>>;
    fn next_sibling(&self, node: &Self::Node) -> Result<Option<Self::Node>>;
    fn virtualization_possible(&self) -> bool {
        false
    }
    #[cfg(unix)]
    fn recheck(&self, node: &Self::Node, wanted: &str, op: Operation) -> Result<Rect> {
        self.live()?;
        ensure!(!self.password(node)?, "Cannot operate a protected element");
        self.item(node, 0, None)?
            .context("Missing control")?
            .verify(wanted, op)
    }
}

#[derive(Serialize)]
pub struct Tree<N> {
    elements: Vec<Item>,
    truncated: bool,
    #[serde(rename = "scanIncomplete")]
    scan_incomplete: bool,
    #[serde(rename = "resultsLimited")]
    results_limited: bool,
    #[serde(
        rename = "virtualizationPossible",
        skip_serializing_if = "std::ops::Not::not"
    )]
    virtualization_possible: bool,
    #[serde(skip)]
    find: bool,
    #[serde(skip)]
    visited: usize,
    #[serde(skip)]
    target: Option<N>,
}
impl<N: Clone> Tree<N> {
    pub fn read(
        provider: &impl Provider<Node = N>,
        root: &N,
        filter: Option<&Selector>,
        wanted: Option<&str>,
    ) -> Result<Self> {
        Self::scan(provider, root, filter, wanted, false)
    }
    pub fn inspect(
        provider: &impl Provider<Node = N>,
        root: &N,
        filter: Option<&Selector>,
    ) -> Result<Self> {
        Self::scan(provider, root, filter, None, filter.is_some())
    }
    fn scan(
        provider: &impl Provider<Node = N>,
        root: &N,
        filter: Option<&Selector>,
        wanted: Option<&str>,
        find: bool,
    ) -> Result<Self> {
        let mut tree = Self {
            elements: vec![],
            truncated: false,
            scan_incomplete: false,
            results_limited: false,
            virtualization_possible: false,
            find,
            visited: 0,
            target: None,
        };
        tree.visit(provider, root, 0, filter, wanted)?;
        // Report provider coverage independently. The host interprets an
        // empty result; a local disappearance wait must fail closed below.
        tree.virtualization_possible = filter.is_some() && provider.virtualization_possible();
        tree.scan_incomplete = tree.truncated;
        tree.truncated |= tree.results_limited;
        if tree.scan_incomplete {
            // Incomplete traversal cannot establish uniqueness. Keep the
            // inspection useful, but never advertise an unusable operation.
            for item in &mut tree.elements {
                item.element = None;
                item.operations.clear();
            }
        }
        Ok(tree)
    }
    fn visit(
        &mut self,
        provider: &impl Provider<Node = N>,
        node: &N,
        depth: u8,
        filter: Option<&Selector>,
        wanted: Option<&str>,
    ) -> Result<()> {
        provider.live()?;
        self.visited += 1;
        // Do not fetch even the name, patterns or children until protection is known.
        // Missing provider data cannot prove absence or authorize an action.
        match provider.password(node) {
            Ok(true) => return Ok(()),
            Err(_) => {
                self.truncated = true;
                return Ok(());
            }
            Ok(false) => (),
        }
        if let Some(item) = provider.item(node, depth, filter)?
            && (filter.is_none() || self.find || item.bounds.is_some())
            && (!self.find
                || filter.is_some_and(|s| {
                    s.matches(&item.role, &item.automation_id, &item.name) && s.state(&item)
                }))
        {
            if wanted.is_some() && item.element.as_deref() == wanted {
                ensure!(
                    self.target.is_none(),
                    "Ambiguous UIA element. Inspect again."
                );
                self.target = Some(node.clone());
            }
            if self.find && self.elements.len() >= 20 {
                self.results_limited = true;
                if item.focused {
                    self.elements[19] = item.for_display();
                }
            } else if wanted.is_none() {
                self.elements.push(item.for_display());
            }
        }
        let mut child = provider.first_child(node)?;
        while let Some(current) = child {
            // Resolve a returned reference with at least the same scan budget.
            // Inspection and event waits keep their original bounds.
            let (max_depth, max_nodes) = if self.find || wanted.is_some() {
                (24, 1024)
            } else {
                (INSPECT_DEPTH, INSPECT_NODES)
            };
            if depth >= max_depth || self.visited >= max_nodes {
                self.truncated = true;
                break;
            }
            self.visit(provider, &current, depth + 1, filter, wanted)?;
            child = provider.next_sibling(&current)?;
        }
        Ok(())
    }
    #[cfg(windows)]
    pub fn needs_focus(&self) -> bool {
        self.find
            && (self.scan_incomplete || self.virtualization_possible && self.elements.is_empty())
            && !self.elements.iter().any(|item| item.focused)
    }
    #[cfg(windows)]
    pub fn add_focus(&mut self, mut item: Item, filter: &Selector) {
        if !self.needs_focus() || !item.focused || !filter.state(&item) {
            return;
        }
        // A focused match outside the traversal cannot prove uniqueness.
        self.scan_incomplete = true;
        self.truncated = true;
        item.element = None;
        if self.elements.len() == 20 {
            self.elements.pop();
            self.results_limited = true;
        }
        self.elements.insert(0, item.for_display());
    }
    pub fn target(self) -> Result<N> {
        ensure!(
            !self.truncated,
            "UIA tree incomplete; cannot verify element identity"
        );
        self.target
            .context("Stale or unavailable UIA element. Inspect again.")
    }
    #[cfg(any(windows, test))]
    pub fn condition(mut self, filter: &Selector, gone: bool) -> Result<(bool, Option<Item>)> {
        ensure!(
            !self.truncated,
            "UIA tree incomplete; cannot confirm control condition"
        );
        // Resolve by identity before testing state; state cannot disambiguate controls.
        ensure!(
            self.elements.len() <= 1,
            "Ambiguous UIA selector. Specify a unique name, role or automationId."
        );
        let item = self.elements.pop();
        let matched = if gone {
            ensure!(
                item.is_some() || !self.virtualization_possible,
                "UIA list may be virtualized; cannot confirm control disappearance"
            );
            item.is_none()
        } else {
            item.as_ref().is_some_and(|v| filter.state(v))
        };
        Ok((matched, item))
    }
}

#[cfg(test)]
mod tests;
