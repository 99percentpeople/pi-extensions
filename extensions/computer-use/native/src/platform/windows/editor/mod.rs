//! A literal edit is not a stream of keystrokes. Only use it on known
//! multi-line controls; custom apps and explicitly paced input need keys.
use anyhow::{Context, Result, ensure};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

#[cfg(windows)]
mod win32;
#[cfg(windows)]
pub(super) use win32::{available, insert};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Kind {
    Edit,
    RichEdit,
}

fn classify(class: &str, style: i32) -> Result<Option<Kind>> {
    let class = class.to_ascii_lowercase();
    // WinForms registers a superclass such as WindowsForms10.RichEdit50W.app.0.…
    let base = class
        .strip_prefix("windowsforms10.")
        .and_then(|s| s.split_once(".app."))
        .map_or(class.as_str(), |(base, _)| base);
    let kind = match base {
        "edit" => Kind::Edit,
        "richedit20w" | "richedit50w" | "richeditd2d" | "richeditd2dpt" => Kind::RichEdit,
        _ => return Ok(None),
    };
    ensure!(
        style != 0 && style & (ES_PASSWORD | ES_READONLY | WS_DISABLED as i32) == 0,
        "Cannot type into a protected, disabled or read-only editor"
    );
    if style & (ES_MULTILINE | ES_NUMBER | ES_LOWERCASE | ES_UPPERCASE) != ES_MULTILINE {
        return Ok(None);
    }
    Ok(Some(kind))
}

/// The edit's selection offsets are UTF-16 units, not bytes or characters.
/// Do not read the document (or the selected text) for verification.
fn replace(
    text: &str,
    eol: &str,
    length: u32,
    limit: u32,
    (start, end): (u32, u32),
    send: impl FnOnce(&[u16]) -> Result<(u32, u32)>,
) -> Result<()> {
    let mut wide: Vec<_> = text.replace('\n', eol).encode_utf16().collect();
    let count = u32::try_from(wide.len())?;
    ensure!(start <= end && end <= length, "Invalid editor selection");
    let expected = start
        .checked_add(count)
        .context("Editor position overflow")?;
    // WM_GETTEXTLENGTH can overestimate (e.g. CRLF in RichEdit). Err on
    // the side of refusing near the limit rather than knowingly truncating.
    ensure!(
        limit == 0 || u64::from(length - (end - start)) + u64::from(count) <= u64::from(limit),
        "Text would exceed the editor limit; nothing inserted"
    );
    wide.push(0);
    // EM_REPLACESEL has no useful return value. A caret check catches
    // dropped/truncated edits, not same-length substitutions by the app.
    let after = send(&wide)?;
    ensure!(
        after == (expected, expected),
        "Unexpected caret after insertion. Text may be incomplete. Observe before retrying."
    );
    Ok(())
}

#[cfg(test)]
mod tests;
