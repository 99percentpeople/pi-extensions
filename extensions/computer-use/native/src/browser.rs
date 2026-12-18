//! Fixed Chromium queries. No caller-supplied host, debugger URL, CDP method,
//! selector or JavaScript expression. Input is a guarded desktop action only.
mod dom;
mod input;
pub use input::{Input, act};
#[cfg(test)]
mod tests;
mod wire;

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json, value::RawValue};
use std::{
    net::{Ipv4Addr, SocketAddr},
    num::NonZeroU16,
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};
use tungstenite::{Message, WebSocket};
use wire::Connection;

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase")]
pub enum Query {
    Tabs {
        port: NonZeroU16,
    },
    #[serde(rename = "browserFind")]
    Find {
        port: NonZeroU16,
        tab: String,
        control: dom::Filter,
    },
}

struct Browser<'a> {
    address: SocketAddr,
    deadline: Instant,
    cancelled: &'a AtomicBool,
}

#[derive(Deserialize)]
struct Page {
    id: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    title: String,
    url: String,
}
fn valid_id(id: &str) -> bool {
    (1..=128).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}
fn internal(url: &str) -> bool {
    let Some((scheme, _)) = url.trim_start().split_once(':') else {
        return false;
    };
    matches!(
        scheme.to_ascii_lowercase().as_str(),
        "chrome"
            | "devtools"
            | "edge"
            | "chrome-extension"
            | "devtools-extension"
            | "edge-extension"
            | "chrome-untrusted"
    )
}
fn clean(text: &str) -> String {
    clean_label(text).0
}
fn clean_label(text: &str) -> (String, bool) {
    let mut out = String::new();
    let mut space = false;
    let mut remaining = 160;
    for ch in text.chars() {
        if ch.is_whitespace() || ch == '\u{feff}' {
            space = !out.is_empty();
            continue;
        }
        let cost = ch.len_utf16() + usize::from(space);
        if cost > remaining {
            return (out, true);
        }
        remaining -= cost;
        if space {
            out.push(' ');
            space = false;
        }
        out.push(ch);
    }
    (out, false)
}

pub fn execute(query: Query, cancelled: &AtomicBool) -> Result<Vec<u8>> {
    let (port, tab) = match query {
        Query::Tabs { port } => (port, None),
        Query::Find { port, tab, control } => {
            control.validate()?;
            (port, Some((tab, control)))
        }
    };
    let browser = Browser {
        address: SocketAddr::from((Ipv4Addr::LOCALHOST, port.get())),
        deadline: Instant::now() + Duration::from_secs(8),
        cancelled,
    };
    let result = browser.inspect(tab);
    browser.check()?;
    // All diagnostics below are fixed local strings. Never forward a response
    // body, page value, supplied tab ID or CDP error message to the agent.
    let data = result.map_err(|err| {
        anyhow::anyhow!(
            "Cannot read browser on {}. Use a dedicated Chromium debugging profile. {err}",
            browser.address
        )
    })?;
    Ok(serde_json::to_vec(&data)?)
}

#[derive(Deserialize)]
struct Reply<'a> {
    id: Option<u32>,
    #[serde(borrow)]
    result: Option<&'a RawValue>,
    error: Option<serde::de::IgnoredAny>,
}

impl Browser<'_> {
    fn inspect(&self, query: Option<(String, dom::Filter)>) -> Result<Value> {
        const UNKNOWN: &str = "Unknown tab ID. Run browser operation tabs again.";
        ensure!(query.as_ref().is_none_or(|(tab, _)| valid_id(tab)), UNKNOWN);
        let body = self.list()?;
        let pages: Vec<Page> =
            serde_json::from_slice(&body).context("Invalid Chromium page list")?;
        let mut pages = pages
            .into_iter()
            .filter(|p| p.kind == "page" && valid_id(&p.id) && !internal(&p.url))
            .take(100);
        let Some((tab, control)) = query else {
            return Ok(
                json!({"tabs":pages.map(|p| json!({"id":p.id,"title":clean(&p.title)})).collect::<Vec<_>>()}),
            );
        };
        let page = pages.find(|p| p.id == tab).context(UNKNOWN)?;
        ensure!(!pages.any(|p| p.id == tab), UNKNOWN);
        // Rebuild the path on the same loopback endpoint. Ignore advertised
        // webSocketDebuggerUrl and any HTTP redirects, even on an SSH target.
        let mut socket = self.socket(&page.id)?;
        let doc = self.call(
            &mut socket,
            1,
            json!({"id":1,"method":"DOM.getDocument","params":{"depth":-1,"pierce":true}}),
        )?;
        let document = dom::document(&doc)?;
        let focused = self.call(
            &mut socket,
            2,
            json!({"id":2,"method":"DOM.querySelector",
            "params":{"nodeId":document.id,"selector":":focus"}}),
        )?;
        let _ = socket.close(None);
        document.find(&focused, &tab, &control)
    }

    fn call(
        &self,
        socket: &mut WebSocket<Connection<'_>>,
        id: u32,
        command: Value,
    ) -> Result<Box<RawValue>> {
        socket
            .send(Message::text(command.to_string()))
            .context("Cannot send browser request")?;
        loop {
            self.check()?;
            let text = match socket.read().context("Cannot read browser reply")? {
                Message::Text(text) => text,
                Message::Ping(_) | Message::Pong(_) => continue,
                _ => bail!("Browser closed the connection or sent a non-text reply"),
            };
            let reply: Reply<'_> = serde_json::from_str(&text).context("Invalid browser reply")?;
            // DOM notifications may arrive between the two command replies.
            if reply.id != Some(id) {
                continue;
            }
            ensure!(
                reply.error.is_none(),
                "Browser refused DOM inspection. Run browser operation tabs again."
            );
            return Ok(reply.result.context("Missing browser reply")?.to_owned());
        }
    }
}
