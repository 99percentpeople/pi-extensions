//! Keep subtrees as borrowed JSON. A huge or deeply nested page must not
//! build a recursive Rust tree, and skipped subtrees never become output.
use super::{clean, internal};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json, value::RawValue};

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
}

pub(super) struct Document<'a> {
    pub id: u32,
    root: &'a RawValue,
}
pub(super) fn document(data: &RawValue) -> Result<Document<'_>> {
    let Root { root } = serde_json::from_str(data.get()).context("Missing DOM root")?;
    let Id { node_id: id } = serde_json::from_str(root.get()).context("Invalid DOM root")?;
    ensure!(id != 0, "Invalid DOM root");
    Ok(Document { id, root })
}
impl Document<'_> {
    pub fn describe(&self, focused: &RawValue) -> Result<Value> {
        let Id { node_id } = serde_json::from_str(focused.get()).context("Invalid focus reply")?;
        let mut tree = Tree {
            focused: node_id,
            rows: Vec::new(),
            truncated: false,
            visited: 0,
        };
        tree.visit(self.root, 0)?;
        Ok(json!({"nodes":tree.rows,"truncated":tree.truncated}))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Node<'a> {
    node_id: u32,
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
struct Tree {
    focused: u32,
    rows: Vec<Value>,
    truncated: bool,
    visited: usize,
}
impl Tree {
    fn visit(&mut self, data: &RawValue, depth: usize) -> Result<()> {
        if self.rows.len() >= MAX_ROWS || depth >= MAX_DEPTH || self.visited >= 4096 {
            self.truncated = true;
            return Ok(());
        }
        self.visited += 1;
        let node: Node<'_> = serde_json::from_str(data.get()).context("Invalid DOM node")?;
        let tag = if node.local_name.is_empty() {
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
            ensure!(depth > 0, "Page changed. Run tabs again.");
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
        let mut attrs = Vec::new();
        for &[key, value] in pairs {
            let key = string(key)?.to_ascii_lowercase();
            match key.as_str() {
                "contenteditable" => editable = true,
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
        self.rows.push(item);
        if editable
            || password
            || tag.eq_ignore_ascii_case("input")
            || tag.eq_ignore_ascii_case("textarea")
        {
            return Ok(());
        }
        for child in node
            .children
            .into_iter()
            .chain(node.shadow_roots)
            .chain(node.content_document)
        {
            if self.rows.len() >= MAX_ROWS || self.visited >= 4096 {
                self.truncated = true;
                break;
            }
            self.visit(child, depth + 1)?;
        }
        Ok(())
    }
}
