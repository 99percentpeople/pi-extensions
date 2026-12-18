//! One temporary Windows clipboard write, one possible shortcut, one cleanup.
//! Keep the transaction independent of Win32 so its failure paths are testable.
use anyhow::{Result, anyhow, bail, ensure};

#[cfg(test)]
#[path = "paste/tests.rs"]
mod tests;

// Only registered formats with self-contained text or text-copy metadata.
// Never replay private/OLE object handles as if they were serialized bytes.
pub fn registered_text(name: &str) -> bool {
    [
        "Rich Text Format",
        "Rich Text Format Without Objects",
        "RTF As Text",
        "HTML Format",
        "text/html",
        "text/rtf",
        "text/plain",
        "CanIncludeInClipboardHistory",
        "CanUploadToCloudClipboard",
        "ExcludeClipboardContentFromMonitorProcessing",
    ]
    .iter()
    .any(|known| name.eq_ignore_ascii_case(known))
}

/// Dropping the lock closes the clipboard, NOT its owner window.
pub trait Locked {
    type Block;
    fn snapshot(&self) -> Result<Vec<Self::Block>>;
    fn clear(&self) -> Result<()>;
    fn put(&self, block: Self::Block) -> Result<()>;
}

fn restore<L: Locked>(clip: &L, old: Vec<L::Block>) -> Result<()> {
    // A failure restoring one format must not discard the others.
    let mut failed = false;
    for block in old {
        failed |= clip.put(block).is_err();
    }
    ensure!(!failed, "Could not restore all clipboard formats");
    Ok(())
}

pub fn temporary<L: Locked>(
    open: impl Fn() -> Result<L>,
    owned_version: impl Fn() -> Option<u32>,
    text: L::Block,
    prepare: impl FnOnce() -> Result<()>,
    confirm: impl FnOnce() -> Result<()>,
    send: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let old = {
        let clip = open()?;
        let old = clip.snapshot()?;
        prepare()?;
        clip.clear()?;
        if let Err(write) = clip.put(text) {
            // EmptyClipboard succeeded and we still hold the exclusive lock.
            restore(&clip, old).map_err(|e| anyhow!("{write}; {e}. Ctrl+V not sent."))?;
            bail!("{write}. Clipboard restored. Ctrl+V not sent.");
        }
        old
    };
    // CloseClipboard can synthesize additional formats and advance the
    // sequence number. Only sample the published version, and only if our
    // still-live HWND owns it. A racing writer must never become our baseline.
    let version = owned_version();
    let mut attempted = false;
    let sent = (|| {
        ensure!(
            version.is_some_and(|v| v != 0),
            "Cannot confirm temporary clipboard"
        );
        confirm()?;
        ensure!(owned_version() == version, "Clipboard changed before paste");
        attempted = true;
        send()
    })();
    // Cleanup is independent of focus, cancellation and the input lease. Only
    // lock acquisition can wait; neither the shortcut nor a write is retried.
    let cleanup = (|| {
        let clip = open()?;
        ensure!(
            version.is_some() && owned_version() == version,
            "Clipboard changed; not overwritten"
        );
        clip.clear()?;
        restore(&clip, old)
    })();
    let state = if attempted {
        "Ctrl+V may have been sent. Observe before retrying."
    } else {
        "Ctrl+V not sent."
    };
    match (sent, cleanup) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(e), Ok(())) => bail!("{e}. Clipboard restored. {state}"),
        (Ok(()), Err(e)) => bail!("Clipboard not restored: {e}. {state}"),
        (Err(e), Err(cleanup)) => bail!("{e}. Clipboard not restored: {cleanup}. {state}"),
    }
}
