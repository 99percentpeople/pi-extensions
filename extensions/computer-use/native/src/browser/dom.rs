//! Keep subtrees as borrowed JSON. A huge or deeply nested page must not
//! build a recursive Rust tree, and skipped subtrees never become output.
use super::{clean, internal};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json, value::RawValue};
use sha2::{Digest, Sha256};

const MAX_DEPTH: usize = 32;
const MAX_ROWS: usize = 300;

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
impl Document<'_> {
    #[cfg(test)]
    pub fn describe(&self, focused: &RawValue) -> Result<Value> {
        self.snapshot(focused, "fixture", None)
            .map(|(tree, _)| tree)
    }
    pub fn snapshot(
        &self,
        focused: &RawValue,
        tab: &str,
        wanted: Option<&str>,
    ) -> Result<(Value, Option<Target>)> {
        let Id { node_id, .. } =
            serde_json::from_str(focused.get()).context("Invalid focus reply")?;
        let mut tree = Tree {
            doc: self.backend,
            tab,
            wanted,
            target: None,
            focused: node_id,
            rows: Vec::new(),
            truncated: false,
            visited: 0,
        };
        tree.visit(self.root, 0, true)?;
        Ok((
            json!({"nodes":tree.rows,"truncated":tree.truncated}),
            tree.target,
        ))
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
    wanted: Option<&'a str>,
    target: Option<Target>,
    focused: u32,
    rows: Vec<Value>,
    truncated: bool,
    visited: usize,
}
impl Tree<'_> {
    fn visit(&mut self, data: &RawValue, depth: usize, main: bool) -> Result<()> {
        if self.rows.len() >= MAX_ROWS || depth >= MAX_DEPTH || self.visited >= 4096 {
            self.truncated = true;
            return Ok(());
        }
        self.visited += 1;
        let node: Node<'_> = serde_json::from_str(data.get()).context("Invalid DOM node")?;
        let tag: &str = if node.local_name.is_empty() {
            &node.node_name
        } else {
            &node.local_name
        };
        if node.node_type == 10
            || node.shadow_root_type.as_deref() == Some("user-agent")
            || matches!(
                tag.to_ascii_lowercase().as_str(),
                "script" | "style" | "noscript" | "template" | "head" | "#comment"
            )
        {
            return Ok(());
        }
        if node.document_url.as_deref().is_some_and(internal) {
            ensure!(depth > 0, "Page changed. Run browser operation tabs again.");
            return Ok(());
        }
        if node.node_type == 3 {
            let text = clean(&string(node.node_value.context("Missing DOM text")?)?);
            if !text.is_empty() {
                self.rows.push(json!({"depth":depth,"text":text}));
            }
            return Ok(());
        }
        let mut item = json!({"depth":depth,"tag":clean(tag)});
        if self.focused != 0 && node.node_id == self.focused {
            item["focused"] = true.into();
        }
        // Do not decode values of unlisted attributes. Classify before
        // reading any labels, even if type=password comes last in the array.
        let (pairs, remainder) = node.attributes.as_chunks::<2>();
        ensure!(remainder.is_empty(), "Invalid DOM attributes");
        let mut editable = false;
        let mut password = false;
        let mut disabled = false;
        let mut attrs = Vec::new();
        for &[key, value] in pairs {
            let key = string(key)?.to_ascii_lowercase();
            match key.as_str() {
                "contenteditable" => editable = true,
                "readonly" | "disabled" | "hidden" | "inert" | "download" => disabled = true,
                "autocomplete" => {
                    password |=
                        string(value)?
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
                            })
                }
                "type" => {
                    let kind = string(value)?;
                    password |= kind.trim().eq_ignore_ascii_case("password");
                    item["type"] = clean(&kind).into();
                }
                "id" | "role" | "aria-label" | "placeholder" | "alt" => attrs.push((key, value)),
                _ => (),
            }
        }
        if !password {
            for (key, value) in attrs {
                item[key] = clean(&string(value)?).into();
            }
        }
        if main
            && !disabled
            && !editable
            && !password
            && self.doc != 0
            && node.backend_node_id != 0
            && node.node_type == 1
        {
            let kind = item["type"].as_str().unwrap_or("text").to_ascii_lowercase();
            let editor = tag == "textarea"
                || tag == "input" && matches!(kind.as_str(), "text" | "search" | "tel" | "url");
            let clickable = matches!(tag, "button" | "a" | "summary")
                || tag == "input"
                    && matches!(kind.as_str(), "button" | "checkbox" | "radio" | "submit");
            if editor || clickable {
                // Use a simple button/link's text as a searchable name and
                // bind it to the reference. Never inspect an editor's children.
                if clickable
                    && tag != "input"
                    && let [child] = node.children.as_slice()
                {
                    let leaf: Node<'_> =
                        serde_json::from_str(child.get()).context("Invalid DOM child")?;
                    if leaf.node_type == 3
                        && let Some(value) = leaf.node_value
                    {
                        item["name"] = clean(&string(value)?).into();
                    }
                }
                let mut identity = item.clone();
                identity.as_object_mut().unwrap().remove("focused");
                let digest = Sha256::digest(serde_json::to_vec(&(
                    self.tab,
                    self.doc,
                    node.backend_node_id,
                    identity,
                ))?);
                let reference = format!("dom:{:.24}", format!("{digest:x}"));
                if self.wanted == Some(&reference) {
                    ensure!(self.target.is_none(), "Ambiguous browser element");
                    self.target = Some(Target {
                        backend: node.backend_node_id,
                        editable: editor,
                        focused: node.node_id == self.focused && self.focused != 0,
                    });
                }
                item["operations"] = if editor {
                    json!(["focus", "type"])
                } else {
                    json!(["click"])
                };
                item["element"] = reference.into();
                if item.get("role").is_none() {
                    item["role"] = tag.into()
                }
                if let Some(label) = item
                    .get("aria-label")
                    .or_else(|| item.get("placeholder"))
                    .cloned()
                {
                    item["name"] = label;
                }
                if let Some(id) = item.get("id").cloned() {
                    item["automationId"] = id;
                }
            }
        }
        self.rows.push(item);
        if editable
            || password
            || tag.eq_ignore_ascii_case("input")
            || tag.eq_ignore_ascii_case("textarea")
        {
            return Ok(());
        }
        for (child, top) in node
            .children
            .into_iter()
            .map(|n| (n, main && !disabled))
            .chain(
                node.shadow_roots
                    .into_iter()
                    .chain(node.content_document)
                    .map(|n| (n, false)),
            )
        {
            if self.rows.len() >= MAX_ROWS || self.visited >= 4096 {
                self.truncated = true;
                break;
            }
            self.visit(child, depth + 1, top)?;
        }
        Ok(())
    }
}
