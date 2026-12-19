//! Borrow CDP subtrees. Only bounded, matching descriptions leave the target;
//! input rechecks the same identities independently of the result budget.
use super::{clean, links, normalized};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json, value::RawValue};
use sha2::{Digest, Sha256};

const MAX_DEPTH: usize = 64;
const MAX_VISITS: usize = 32768;
const MAX_RESULTS: usize = 200;
const MAX_BYTES: usize = 32 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Filter {
    name: Option<String>,
    automation_id: Option<String>,
    role: Option<String>,
    role_alias: Option<String>,
    within: Option<String>,
    limit: Option<usize>,
    #[serde(default)]
    offset: usize,
    #[serde(default)]
    preview_chars: usize,
    #[serde(default)]
    chunk_text: bool,
    #[serde(default)]
    content_roles: Vec<String>,
}
impl Filter {
    pub(super) fn validate(&self) -> Result<()> {
        ensure!(
            self.name.is_some() || self.automation_id.is_some() || self.role.is_some(),
            "Missing browser filter"
        );
        ensure!(
            self.limit.is_none_or(|v| (1..=MAX_RESULTS).contains(&v)) && self.preview_chars <= 1024,
            "Invalid browser page size"
        );
        ensure!(
            !self.chunk_text || (self.within.is_some() && self.role.as_deref() == Some("text")),
            "Text fragments require a container"
        );
        for s in [
            &self.name,
            &self.automation_id,
            &self.role,
            &self.role_alias,
        ]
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
    // Roles are not an allowlist. A tag remains searchable even when an
    // explicit ARIA role overrides its implicit semantics.
    fn matches_role(&self, tag: &str, role: &str) -> bool {
        let matches = |v: &str| {
            tag.eq_ignore_ascii_case(v)
                || role
                    .split_ascii_whitespace()
                    .any(|r| r.eq_ignore_ascii_case(v))
                || (v.eq_ignore_ascii_case("link") && matches!(tag, "a" | "area"))
        };
        (!self.chunk_text && self.role.as_deref().is_none_or(matches))
            || self.role_alias.as_deref().is_some_and(matches)
    }
    fn matches(&self, row: &Value) -> bool {
        self.automation_id
            .as_ref()
            .is_none_or(|v| row["automationId"] == *v)
            && self.name.as_ref().is_none_or(|v| row["name"] == *v)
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
        let Id { node_id, .. } =
            serde_json::from_str(focused.get()).context("Invalid focus reply")?;
        let tree = self.scan(node_id, tab, Search::Find(filter), &filter.content_roles)?;
        Ok(
            json!({"elements":tree.rows,"truncated":tree.incomplete || tree.limited,
            "scanIncomplete":tree.incomplete,"resultsLimited":tree.limited}),
        )
    }
    pub fn target(
        &self,
        tab: &str,
        reference: &str,
        content_roles: &[String],
    ) -> Result<Option<Target>> {
        Ok(self
            .scan(0, tab, Search::Target(reference), content_roles)?
            .target)
    }
    fn scan<'a>(
        &self,
        focused: u32,
        tab: &'a str,
        search: Search<'a>,
        content_roles: &'a [String],
    ) -> Result<Tree<'a>> {
        ensure!(
            content_roles.len() <= 8
                && content_roles
                    .iter()
                    .all(|role| (1..=32).contains(&role.len())
                        && role.bytes().all(|b| b.is_ascii_lowercase())),
            "Invalid content roles"
        );
        let scoped = matches!(search, Search::Find(f) if f.within.is_some());
        let mut tree = Tree {
            doc: self.backend,
            base: None,
            inside: !scoped,
            found: false,
            previews: Vec::new(),
            skipped: 0,
            tab,
            search,
            content_roles,
            target: None,
            focused,
            rows: Vec::new(),
            incomplete: false,
            limited: false,
            visited: 0,
            bytes: 2,
        };
        tree.visit(self.root, 0, Scope::Main, false)?;
        ensure!(
            !scoped || tree.found,
            "Container unavailable or changed. Run browser find again."
        );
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
    #[serde(rename = "baseURL")]
    base_url: Option<String>,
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
fn dom_id(parts: &impl serde::Serialize) -> Result<String> {
    let digest = Sha256::digest(serde_json::to_vec(parts)?);
    Ok(format!("dom:{:.24}", format!("{digest:x}")))
}
pub(super) struct Target {
    pub backend: u32,
    pub editable: bool,
}

#[derive(Clone, Copy)]
enum Scope {
    Main,
    ShadowRoot,
    ReadOnly,
}
struct Tree<'a> {
    doc: u32,
    base: Option<url::Url>,
    inside: bool,
    found: bool,
    previews: Vec<String>,
    skipped: usize,
    tab: &'a str,
    search: Search<'a>,
    content_roles: &'a [String],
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
            && self.inside
            && !self.limited
            && !(name_clipped && filter.name.is_some())
            && filter.matches(&row)
        {
            if self.skipped < filter.offset {
                self.skipped += 1;
                return Ok(());
            }
            if name_clipped {
                row["textTruncated"] = true.into();
            }
            // Stop at the first omitted match, never skip a large row and
            // emit a later one. Offsets count matches, not visited DOM nodes.
            self.bytes += usize::from(!self.rows.is_empty()) + serde_json::to_vec(&row)?.len();
            self.limited = self.rows.len() == filter.limit.unwrap_or(50) || self.bytes > MAX_BYTES;
            if !self.limited {
                self.rows.push(row);
            }
        }
        Ok(())
    }
    // Previews and reads consume the same filtered text nodes as role:text.
    // Keep preview text separate from action labels and their identity hashes.
    fn text(&mut self, raw: &str, requested: bool) -> Result<()> {
        let Search::Find(filter) = self.search else {
            return Ok(());
        };
        for preview in &mut self.previews {
            let remaining = (filter.preview_chars + 1).saturating_sub(preview.chars().count());
            if remaining != 0 && !raw.trim().is_empty() {
                let separator = (!preview.is_empty()).then_some(' ');
                preview.extend(separator.into_iter().chain(normalized(raw)).take(remaining));
            }
        }
        if !requested {
            return Ok(());
        }
        if filter.chunk_text {
            let mut chars = normalized(raw);
            let mut continued = false;
            while !self.limited {
                let part: String = chars.by_ref().take(1024).collect();
                if part.is_empty() {
                    break;
                }
                self.emit(
                    json!({"role":"text", "name":part, "continued":continued}),
                    false,
                )?;
                continued = true;
            }
        } else {
            let (text, clipped) = super::clean_label(raw);
            if !text.is_empty() {
                self.emit(json!({"role":"text","name":text}), clipped)?;
            }
        }
        Ok(())
    }

    // Only propagate names through already classified light-DOM children.
    fn visit(
        &mut self,
        data: &RawValue,
        depth: usize,
        scope: Scope,
        naming: bool,
    ) -> Result<(String, bool)> {
        let empty = (String::new(), false);
        if self.limited || (self.found && !self.inside) {
            return Ok(empty);
        }
        if depth >= MAX_DEPTH || self.visited >= MAX_VISITS {
            self.incomplete |= self.inside;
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
        if node.node_type == 9 {
            self.base = node
                .base_url
                .or(node.document_url)
                .filter(|s| s.len() <= 16384)
                .and_then(|s| url::Url::parse(&s).ok());
        }
        if node.node_type == 3 {
            let requested = self.inside
                && matches!(self.search, Search::Find(f) if f.role.as_ref().is_some_and(|role| role.eq_ignore_ascii_case("text")));
            if !naming && !requested && self.previews.is_empty() {
                return Ok(empty);
            }
            let raw = string(node.node_value.context("Missing DOM text")?)?;
            self.text(&raw, requested)?;
            return Ok(if naming {
                super::clean_label(&raw)
            } else {
                empty
            });
        }
        let (pairs, remainder) = node.attributes.as_chunks::<2>();
        ensure!(remainder.is_empty(), "Invalid DOM attributes");
        let mut disabled = false;
        let mut editable = false;
        let mut aria_role = String::new();
        let mut href = None;
        let mut kind = String::new();
        let mut attrs = Vec::new();
        for &[key, value] in pairs {
            let key = string(key)?.to_ascii_lowercase();
            match key.as_str() {
                "hidden" | "inert" => return Ok(empty),
                // A declared role or label is searchable, but never walk
                // editable content or derive an action from that metadata.
                "contenteditable" => editable = !string(value)?.eq_ignore_ascii_case("false"),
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
                "role" => aria_role = string(value)?.trim().to_ascii_lowercase(),
                "href" => href = Some(value),
                "id" | "aria-label" | "placeholder" | "alt" => attrs.push((key, value)),
                _ => (),
            }
        }
        // Descend into author shadow trees without crossing an iframe, a
        // disabled host or a closed root. Recheck each live host at dispatch.
        let main = !disabled
            && !editable
            && match scope {
                Scope::Main => true,
                Scope::ShadowRoot => {
                    node.node_type == 11 && node.shadow_root_type.as_deref() == Some("open")
                }
                Scope::ReadOnly => false,
            };
        let editor = tag == "textarea"
            || tag == "input" && matches!(kind.as_str(), "" | "text" | "search" | "tel" | "url");
        let clickable = matches!(tag, "button" | "a" | "summary")
            || tag == "input"
                && matches!(kind.as_str(), "button" | "checkbox" | "radio" | "submit");
        // Pointer activation is independent of the keyboard tab order.
        let names_from_text = clickable || self.content_roles.contains(&aria_role);
        let custom_button = matches!(tag, "div" | "span") && aria_role == "button" && !naming;
        let actionable = editor || clickable || custom_button;
        let role = match tag {
            _ if !aria_role.is_empty() => &aria_role,
            "input" if kind == "search" => "searchbox",
            "input" | "textarea" if editor => "textbox",
            "input" if matches!(kind.as_str(), "checkbox" | "radio") => &kind,
            "input" if clickable => "button",
            "a" | "area" => "link",
            _ => tag,
        };
        let wanted = self.inside
            && node.node_type == 1
            && match self.search {
                Search::Find(f) => f.matches_role(tag, role),
                Search::Target(_) => actionable,
            };
        let descend = !editable && !matches!(tag, "input" | "textarea");
        let bind = main && self.doc != 0 && node.backend_node_id != 0;
        // A read handle is not an input handle. Revalidate it before
        // collecting descendants, so a missing scope never widens the query.
        let container = descend
            && node.node_type == 1
            && !names_from_text
            && !matches!(tag, "html" | "body" | "area")
            && (!node.children.is_empty() || !node.shadow_roots.is_empty());
        let preview =
            container && wanted && matches!(self.search, Search::Find(f) if f.preview_chars > 0);
        let mut reference = None;
        if bind && container && (!self.inside || preview) {
            reference = Some(dom_id(&(
                "read",
                self.tab,
                self.doc,
                node.backend_node_id,
                depth,
                tag,
                role,
                &attrs,
            ))?);
        }
        let enter = !self.inside && matches!(self.search, Search::Find(f) if reference == f.within);
        if enter {
            self.found = true;
            self.inside = true;
        }
        if preview {
            self.previews.push(String::new());
        }
        let mut label = String::new();
        let mut clipped_label = false;
        if descend {
            for child in node.children {
                if self.limited || (self.found && !self.inside) {
                    break;
                }
                if self.visited >= MAX_VISITS {
                    self.incomplete |= self.inside;
                    clipped_label = true;
                    break;
                }
                let (part, clipped) = self.visit(
                    child,
                    depth + 1,
                    if main { Scope::Main } else { Scope::ReadOnly },
                    naming || names_from_text,
                )?;
                clipped_label |= clipped;
                if (naming || names_from_text) && !part.is_empty() && label.len() < 640 {
                    if !label.is_empty() {
                        label.push(' ');
                    }
                    label.push_str(&part);
                }
            }
            for child in node.shadow_roots {
                if self.visited >= MAX_VISITS {
                    self.incomplete |= self.inside;
                    break;
                }
                self.visit(
                    child,
                    depth + 1,
                    if main {
                        Scope::ShadowRoot
                    } else {
                        Scope::ReadOnly
                    },
                    false,
                )?;
            }
            if let Some(frame) = node.content_document {
                let base = self.base.take();
                self.visit(frame, depth + 1, Scope::ReadOnly, false)?;
                self.base = base;
            }
        }
        if enter {
            self.inside = false;
        }
        let body = if preview { self.previews.pop() } else { None };
        if !wanted || self.limited {
            return Ok((label, clipped_label));
        }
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
        } else if names_from_text && !label.is_empty() {
            let (name, clipped) = super::clean_label(&label);
            row["name"] = name.into();
            name_clipped = clipped || clipped_label;
        }
        if let Some(text) = body
            && let Search::Find(filter) = self.search
        {
            if text.chars().count() > filter.preview_chars || clipped_label {
                row["textTruncated"] = true.into();
            }
            row["text"] = text
                .chars()
                .take(filter.preview_chars)
                .collect::<String>()
                .into();
            if let Some(id) = reference {
                row["element"] = id.into();
                row["operations"] = json!(["read"]);
            }
        }
        let destination = match href {
            Some(value)
                if !editable
                    && (matches!(tag, "a" | "area")
                        || role.split_ascii_whitespace().any(|r| r == "link")) =>
            {
                links::describe(&mut row, self.base.as_ref(), &string(value)?)
            }
            _ => None,
        };
        let focused = self.focused != 0 && node.node_id == self.focused;
        if bind && actionable {
            let reference = dom_id(&(
                self.tab,
                self.doc,
                node.backend_node_id,
                depth,
                &row,
                &label,
                name_clipped,
                destination,
            ))?;
            if matches!(self.search, Search::Target(wanted) if wanted == reference) {
                ensure!(self.target.is_none(), "Ambiguous browser element");
                self.target = Some(Target {
                    backend: node.backend_node_id,
                    editable: editor,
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
