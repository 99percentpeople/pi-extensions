use super::{Desktop, focus, input};
use crate::protocol::{ClipboardOp, check_text};
use anyhow::{Context, Result, ensure};
use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
use objc2_core_graphics::{CGEventFlags, CGPreflightPostEventAccess};
use objc2_foundation::NSString;
use serde_json::{Value, json};
use std::{thread, time::Duration};

fn read(p: &NSPasteboard) -> Result<String> {
    let text = p
        .stringForType(unsafe { NSPasteboardTypeString })
        .context("No clipboard text")?;
    ensure!(text.length() <= 16384, "Clipboard too large");
    Ok(text.to_string())
}
fn write(p: &NSPasteboard, text: Option<&str>) -> Result<isize> {
    let version = p.clearContents();
    if let Some(text) = text {
        ensure!(
            p.changeCount() == version
                && p.setString_forType(&NSString::from_str(text), unsafe {
                    NSPasteboardTypeString
                }),
            "Cannot write clipboard"
        );
    }
    Ok(version)
}
pub(super) fn run(d: &Desktop, op: &ClipboardOp) -> Result<Value> {
    let p = NSPasteboard::generalPasteboard();
    match op {
        ClipboardOp::Status => {
            let version = p.changeCount();
            let types = p.types().context("Cannot check clipboard formats")?;
            let has = |names: &[&str]| {
                types
                    .iter()
                    .any(|t| names.contains(&t.to_string().as_str()))
            };
            let result = json!({"empty":types.is_empty(),
                "hasText":has(&["public.utf8-plain-text", "NSStringPboardType", "public.plain-text"]),
                "hasImage":has(&["public.png", "public.tiff", "public.jpeg", "public.heic", "com.compuserve.gif"]),
                "hasFiles":has(&["public.file-url", "NSFilenamesPboardType"])});
            ensure!(p.changeCount() == version, "Clipboard changed");
            Ok(result)
        }
        ClipboardOp::Clear => {
            d.live()?;
            let version = write(&p, None)?;
            ensure!(p.changeCount() == version, "Clipboard changed");
            Ok(json!({"cleared":true}))
        }
        ClipboardOp::Copy { focus_id } | ClipboardOp::PasteCurrent { focus_id } => {
            let copy = matches!(op, ClipboardOp::Copy { .. });
            let before = p.changeCount();
            if !copy {
                ensure!(
                    p.types().is_some_and(|t| !t.is_empty()),
                    "Clipboard is empty or unavailable"
                );
            }
            let target = focus::read()?;
            ensure!(
                CGPreflightPostEventAccess() && target.can_type() && target.focus_id == *focus_id,
                "Focus changed or protected field"
            );
            d.live()?;
            ensure!(p.changeCount() == before, "Clipboard changed");
            input::press(if copy { 8 } else { 9 }, CGEventFlags::MaskCommand, &[])?;
            if copy {
                crate::plan::observe_copy(|| {
                    d.live()?;
                    Ok(p.changeCount() != before && p.types().is_some_and(|t| !t.is_empty()))
                })
            } else {
                Ok(json!({"sent":true}))
            }
        }
        ClipboardOp::Read => Ok(json!({"text":read(&p)?})),
        ClipboardOp::Write { text } => {
            check_text(text, true)?;
            d.live()?;
            write(&p, Some(text))?;
            Ok(json!({"written":true}))
        }
        ClipboardOp::Paste { text, focus_id } => {
            check_text(text, false)?;
            let target = focus::read()?;
            ensure!(
                CGPreflightPostEventAccess() && target.can_type() && target.focus_id == *focus_id,
                "Focus changed or protected field"
            );
            let initial = p.changeCount();
            let items = p.pasteboardItems().context("Cannot check clipboard")?;
            let previous = if items.is_empty() {
                None
            } else {
                let types = p.types().context("Unknown clipboard type")?;
                ensure!(
                    items.len() == 1
                        && types.iter().all(|t| matches!(
                            t.to_string().as_str(),
                            "public.utf8-plain-text" | "NSStringPboardType"
                        )),
                    "Cannot preserve rich clipboard contents"
                );
                Some(read(&p)?)
            };
            d.live()?;
            ensure!(p.changeCount() == initial, "Clipboard changed");
            let version = write(&p, Some(text))?;
            let sent = (|| -> Result<()> {
                let now = focus::read()?;
                ensure!(
                    target.same(&now) && now.can_type() && p.changeCount() == version,
                    "Clipboard or focus changed"
                );
                d.live()?;
                input::press(9, CGEventFlags::MaskCommand, &[])?;
                thread::sleep(Duration::from_millis(300));
                Ok(())
            })();
            ensure!(
                p.changeCount() == version,
                "Clipboard changed; not restored. Observe before retrying."
            );
            write(&p, previous.as_deref())
                .context("Clipboard restore failed. Observe before retrying.")?;
            sent?;
            Ok(json!({"sent":true,"typeMethod":"paste"}))
        }
    }
}
