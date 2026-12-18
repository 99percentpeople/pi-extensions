//! Borrow CDP subtrees. Only bounded, matching descriptions leave the target;
//! input rechecks the same identities independently of the result budget.
use super::{clean, internal};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json, value::RawValue};
use sha2::{Digest, Sha256};

const MAX_DEPTH: usize = 32;
const MAX_VISITS: usize = 32768;
const MAX_RESULTS: usize = 20;
const MAX_BYTES: usize = 8192;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Filter {
    name: Option<String>,
    automation_id: Option<String>,
    role: Option<String>,
}
impl Filter {
    pub(super) fn validate(&self) -> Result<()> {
        ensure!(
            self.name.is_some() || self.automation_id.is_some() || self.role.is_some(),
            "Missing browser filter"
        );
        for s in [&self.name, &self.automation_id, &self.role]
            .into_iter()
            .flatten()
        {
            ensure!(
                !s.trim().is_empty() && s.encode_utf16().count() <= 160,
                "Invalid browser filter"
            );
        }
        Ok(())
    }
    fn matches(&self, row: &Value) -> bool {
        self.automation_id
            .as_ref()
            .is_none_or(|v| row["automationId"] == *v)
            && self.name.as_ref().is_none_or(|v| row["name"] == *v)
            && self.role.as_ref().is_none_or(|v| {
                row["role"] == *v
                    || row["tag"] == *v
                    || v == "textbox" && row["role"] == "searchbox"
            })
    }
}

#[derive(Deserialize)]
struct Root<'a> {
    #[serde(borrow)]
    root: &'a RawValue,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Id {
    node_id: u32,
    #[serde(default)]
    backend_node_id: u32,
}

pub(super) struct Document<'a> {
    pub id: u32,
    backend: u32,
    root: &'a RawValue,
}
pub(super) fn document(data: &RawValue) -> Result<Document<'_>> {
    let Root { root } = serde_json::from_str(data.get()).context("Missing DOM root")?;
    let Id {
        node_id: id,
        backend_node_id: backend,
    } = serde_json::from_str(root.get()).context("Invalid DOM root")?;
    ensure!(id != 0, "Invalid DOM root");
    Ok(Document { id, backend, root })
}
enum Search<'a> {
    Find(&'a Filter),
    Target(&'a str),
}
impl Document<'_> {
    pub fn find(&self, focused: &RawValue, tab: &str, filter: &Filter) -> Result<Value> {
        filter.validate()?;
        let tree = self.scan(focused, tab, Search::Find(filter))?;
        Ok(
            json!({"elements":tree.rows,"truncated":tree.incomplete || tree.limited,
            "scanIncomplete":tree.incomplete,"resultsLimited":tree.limited}),
        )
    }
    pub fn target(&self, focused: &RawValue, tab: &str, reference: &str) -> Result<Option<Target>> {
        Ok(self.scan(focused, tab, Search::Target(reference))?.target)
    }
    fn scan<'a>(&self, focused: &RawValue, tab: &'a str, search: Search<'a>) -> Result<Tree<'a>> {
        let Id { node_id, .. } =
            serde_json::from_str(focused.get()).context("Invalid focus reply")?;
        let mut tree = Tree {
            doc: self.backend,
            tab,
            search,
            target: None,
            focused: node_id,
            rows: Vec::new(),
            incomplete: false,
            limited: false,
            visited: 0,
            bytes: 2,
        };
        tree.visit(self.root, 0, true, false)?;
        Ok(tree)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Node<'a> {
    node_id: u32,
    #[serde(default)]
    backend_node_id: u32,
    node_type: u16,
    node_name: String,
    #[serde(default)]
    local_name: String,
    #[serde(rename = "documentURL")]
    document_url: Option<String>,
    shadow_root_type: Option<String>,
    #[serde(borrow)]
    node_value: Option<&'a RawValue>,
    #[serde(default, borrow)]
    attributes: Vec<&'a RawValue>,
    #[serde(default, borrow)]
    children: Vec<&'a RawValue>,
    #[serde(default, borrow)]
    shadow_roots: Vec<&'a RawValue>,
    #[serde(borrow)]
    content_document: Option<&'a RawValue>,
}
fn string(v: &RawValue) -> Result<String> {
    serde_json::from_str(v.get()).context("Invalid DOM string")
}
pub(super) struct Target {
    pub backend: u32,
    pub editable: bool,
    pub focused: bool,
}
struct Tree<'a> {
    doc: u32,
    tab: &'a str,
    search: Search<'a>,
    target: Option<Target>,
    focused: u32,
    rows: Vec<Value>,
    incomplete: bool,
    limited: bool,
    bytes: usize,
    visited: usize,
}
impl Tree<'_> {
    fn emit(&mut self, mut row: Value, name_clipped: bool) -> Result<()> {
        // A clipped label is useful for display, never an exact name match.
        if let Search::Find(filter) = self.search
            && !(name_clipped && filter.name.is_some())
            && filter.matches(&row)
        {
            if name_clipped {
                row["textTruncated"] = true.into();
            }
            self.bytes += 1 + serde_json::to_vec(&row)?.len();
            if self.rows.len() == MAX_RESULTS || self.bytes > MAX_BYTES {
                self.limited = true;
            } else {
                self.rows.push(row);
            }
        }
        Ok(())
    }
    // Only propagate text to a clickable ancestor through already classified
    // light-DOM children. Never concatenate an editor, frame or shadow tree.
    fn visit(
        &mut self,
        data: &RawValue,
        depth: usize,
        main: bool,
        naming: bool,
    ) -> Result<(String, bool)> {
        let empty = (String::new(), false);
        if depth >= MAX_DEPTH || self.visited >= MAX_VISITS {
            self.incomplete = true;
            return Ok((String::new(), true));
        }
        self.visited += 1;
        let node: Node<'_> = serde_json::from_str(data.get()).context("Invalid DOM node")?;
        let tag = if node.local_name.is_empty() {
            &node.node_name
        } else {
            &node.local_name
        }
        .to_ascii_lowercase();
        let tag = tag.as_str();
        if node.node_type == 10
            || node.shadow_root_type.as_deref() == Some("user-agent")
            || matches!(
                tag,
                "script" | "style" | "noscript" | "template" | "head" | "#comment"
            )
        {
            return Ok(empty);
        }
        if node.document_url.as_deref().is_some_and(internal) {
            ensure!(depth > 0, "Page changed. Run browser operation tabs again.");
            return Ok(empty);
        }
        if node.node_type == 3 {
            let requested =
                matches!(self.search, Search::Find(f) if f.role.as_deref() == Some("text"));
            if !naming && !requested {
                return Ok(empty);
            }
            let raw = string(node.node_value.context("Missing DOM text")?)?;
            let (text, truncated) = super::clean_label(&raw);
            if requested && !text.is_empty() {
                self.emit(json!({"role":"text","name":text}), truncated)?;
            }
            return Ok((text, truncated));
        }
        let (pairs, remainder) = node.attributes.as_chunks::<2>();
        ensure!(remainder.is_empty(), "Invalid DOM attributes");
        let mut disabled = false;
        let mut kind = String::new();
        let mut attrs = Vec::new();
        for &[key, value] in pairs {
            let key = string(key)?.to_ascii_lowercase();
            match key.as_str() {
                "contenteditable" | "hidden" | "inert" => return Ok(empty),
                "aria-hidden" if string(value)?.eq_ignore_ascii_case("true") => {
                    return Ok(empty);
                }
                "readonly" | "disabled" | "download" => disabled = true,
                "aria-disabled" if string(value)?.eq_ignore_ascii_case("true") => disabled = true,
                "autocomplete"
                    if string(value)?
                        .to_ascii_lowercase()
                        .split_whitespace()
                        .any(|token| {
                            matches!(
                                token,
                                "current-password"
                                    | "new-password"
                                    | "one-time-code"
                                    | "cc-csc"
                                    | "cc-number"
                            )
                        }) =>
                {
                    return Ok(empty);
                }
                "type" => {
                    kind = string(value)?.trim().to_ascii_lowercase();
                    if matches!(kind.as_str(), "password" | "hidden") {
                        return Ok(empty);
                    }
                }
                "id" | "role" | "aria-label" | "placeholder" | "alt" => attrs.push((key, value)),
                _ => (),
            }
        }
        let editor = tag == "textarea"
            || tag == "input" && matches!(kind.as_str(), "" | "text" | "search" | "tel" | "url");
        let clickable = matches!(tag, "button" | "a" | "summary")
            || tag == "input"
                && matches!(kind.as_str(), "button" | "checkbox" | "radio" | "submit");
        let mut label = String::new();
        let mut clipped_label = false;
        if !matches!(tag, "input" | "textarea") {
            for child in node.children {
                if self.visited >= MAX_VISITS {
                    self.incomplete = true;
                    clipped_label = true;
                    break;
                }
                let (part, clipped) =
                    self.visit(child, depth + 1, main && !disabled, naming || clickable)?;
                clipped_label |= clipped;
                if (naming || clickable) && !part.is_empty() && label.len() < 640 {
                    if !label.is_empty() {
                        label.push(' ');
                    }
                    label.push_str(&part);
                }
            }
            for child in node.shadow_roots.into_iter().chain(node.content_document) {
                if self.visited >= MAX_VISITS {
                    self.incomplete = true;
                    break;
                }
                self.visit(child, depth + 1, false, false)?;
            }
        }
        if node.node_type != 1 || (!editor && !clickable && attrs.is_empty()) {
            return Ok((label, clipped_label));
        }
        let role = match tag {
            "input" if kind == "search" => "searchbox",
            "input" | "textarea" if editor => "textbox",
            "input" if matches!(kind.as_str(), "checkbox" | "radio") => &kind,
            "input" if clickable => "button",
            "a" => "link",
            _ => tag,
        };
        let mut row = json!({"tag":clean(tag),"role":clean(role)});
        if !kind.is_empty() {
            row["type"] = clean(&kind).into();
        }
        let mut clipped_attrs = Vec::new();
        for (key, value) in &attrs {
            let (value, clipped) = super::clean_label(&string(value)?);
            if clipped && key == "id" {
                continue;
            }
            if clipped {
                clipped_attrs.push(key.as_str());
                row["textTruncated"] = true.into();
            }
            if !value.is_empty() {
                row[key] = value.into();
            }
        }
        if let Some(id) = row.get("id").cloned() {
            row["automationId"] = id;
        }
        let mut name_clipped = false;
        if let Some(key) = ["aria-label", "placeholder", "alt"]
            .into_iter()
            .find(|k| row.get(*k).is_some())
        {
            row["name"] = row[key].clone();
            name_clipped = clipped_attrs.contains(&key);
        } else if clickable && !label.is_empty() {
            let (name, clipped) = super::clean_label(&label);
            row["name"] = name.into();
            name_clipped = clipped || clipped_label;
        }
        let focused = self.focused != 0 && node.node_id == self.focused;
        if main && !disabled && self.doc != 0 && node.backend_node_id != 0 && (editor || clickable)
        {
            let digest = Sha256::digest(serde_json::to_vec(&(
                self.tab,
                self.doc,
                node.backend_node_id,
                depth,
                &row,
                &label,
                name_clipped,
            ))?);
            let reference = format!("dom:{:.24}", format!("{digest:x}"));
            if matches!(self.search, Search::Target(wanted) if wanted == reference) {
                ensure!(self.target.is_none(), "Ambiguous browser element");
                self.target = Some(Target {
                    backend: node.backend_node_id,
                    editable: editor,
                    focused,
                });
            }
            row["operations"] = if editor {
                json!(["focus", "type"])
            } else {
                json!(["click"])
            };
            row["element"] = reference.into();
        }
        if focused {
            row["focused"] = true.into();
        }
        self.emit(row, name_clipped)?;
        Ok((label, clipped_label))
    }
}
