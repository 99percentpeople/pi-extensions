//! Resolve links against the owning document without following or rewriting them.
use serde_json::Value;
use sha2::{Digest, Sha256};
use url::Url;

pub(super) fn describe(row: &mut Value, base: Option<&Url>, href: &str) -> Option<[u8; 32]> {
    let url = Url::options().base_url(base).parse(href).ok()?;
    if url.has_host()
        && !matches!(url.scheme(), "javascript" | "data" | "file" | "blob")
        && url.as_str().len() <= 4096
    {
        row["href"] = url.as_str().into();
    } else {
        row["hrefRedacted"] = true.into();
    }
    // Revalidate the destination even when it does not fit in the response.
    Some(Sha256::digest(url.as_str()).into())
}
