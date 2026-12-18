use super::{Desktop, focus};
use crate::{
    protocol::{ClipboardOp, check_text},
    windows_keys::Keys,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::ptr::{null, null_mut};
use windows_sys::{
    Win32::{
        Foundation::*,
        System::{
            DataExchange::*,
            Memory::*,
            Ole::{CF_LOCALE, CF_OEMTEXT, CF_TEXT, CF_UNICODETEXT},
        },
        UI::{Input::KeyboardAndMouse::VK_CONTROL, WindowsAndMessaging::*},
    },
    core::w,
};

struct Open(HWND);
impl Drop for Open {
    fn drop(&mut self) {
        unsafe {
            CloseClipboard();
            DestroyWindow(self.0);
        }
    }
}
impl Open {
    fn acquire() -> Result<Self> {
        unsafe {
            let hwnd = CreateWindowExW(
                0,
                w!("STATIC"),
                null(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                null_mut(),
                null_mut(),
                null(),
            );
            ensure!(!hwnd.is_null(), "Cannot create clipboard owner");
            if OpenClipboard(hwnd) == 0 {
                DestroyWindow(hwnd);
                anyhow::bail!("Clipboard is busy");
            }
            Ok(Self(hwnd))
        }
    }
    fn read(&self) -> Result<String> {
        unsafe {
            let h = GetClipboardData(CF_UNICODETEXT.into());
            ensure!(!h.is_null(), "No plain text on clipboard");
            let n = GlobalSize(h) / 2;
            ensure!((1..=32768).contains(&n), "Clipboard too large");
            let p = GlobalLock(h).cast::<u16>();
            ensure!(!p.is_null(), "Cannot lock clipboard data");
            let units = std::slice::from_raw_parts(p, n);
            let data = units
                .iter()
                .position(|u| *u == 0)
                .map(|end| units[..end].to_vec());
            GlobalUnlock(h);
            let text = String::from_utf16(&data.context("Invalid clipboard data")?)
                .context("Invalid UTF-16 clipboard")?;
            ensure!(text.encode_utf16().count() <= 16384, "Clipboard too large");
            Ok(text)
        }
    }
    fn snapshot(&self) -> Result<Option<String>> {
        let count = unsafe { CountClipboardFormats() };
        ensure!(
            (0..=4).contains(&count),
            "Cannot preserve rich clipboard contents"
        );
        let mut id = 0;
        for _ in 0..count {
            id = unsafe { EnumClipboardFormats(id) };
            ensure!(
                [CF_TEXT, CF_UNICODETEXT, CF_LOCALE, CF_OEMTEXT]
                    .iter()
                    .any(|&v| u32::from(v) == id),
                "Cannot preserve non-text clipboard"
            );
        }
        if count == 0 {
            Ok(None)
        } else {
            self.read().map(Some)
        }
    }
    fn set(&self, text: Option<&str>) -> Result<()> {
        unsafe {
            let Some(text) = text else {
                ensure!(EmptyClipboard() != 0, "Cannot clear clipboard");
                return Ok(());
            };
            let data = text.encode_utf16().chain([0]).collect::<Vec<_>>();
            let handle = GlobalAlloc(GMEM_MOVEABLE, data.len() * 2);
            ensure!(!handle.is_null(), "Cannot allocate clipboard data");
            let p = GlobalLock(handle).cast::<u16>();
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
                GlobalUnlock(handle);
                if EmptyClipboard() != 0
                    && !SetClipboardData(CF_UNICODETEXT.into(), handle).is_null()
                {
                    return Ok(());
                }
            }
            GlobalFree(handle);
            anyhow::bail!("Cannot write clipboard")
        }
    }
}

pub(super) fn run(d: &Desktop, op: &ClipboardOp) -> Result<Value> {
    match op {
        ClipboardOp::Read => Ok(json!({"text":Open::acquire()?.read()?})),
        ClipboardOp::Write { text } => {
            check_text(text, true)?;
            let clip = Open::acquire()?;
            d.live()?;
            clip.set(Some(text))?;
            Ok(json!({"written":true}))
        }
        ClipboardOp::Paste { text, focus_id } => {
            check_text(text, false)?;
            let target = focus::read()?;
            ensure!(
                !target.protected() && target.focus_id == *focus_id,
                "Focus changed or protected field"
            );
            let (old, seq) = {
                let clip = Open::acquire()?;
                let old = clip.snapshot()?;
                d.check_keyboard(&target)?;
                clip.set(Some(&text.replace('\n', "\r\n")))?;
                (old, unsafe { GetClipboardSequenceNumber() })
            };
            let sent = (|| -> Result<()> {
                let current = focus::read()?;
                ensure!(
                    !current.protected()
                        && current.focus_id == *focus_id
                        && seq != 0
                        && unsafe { GetClipboardSequenceNumber() } == seq,
                    "Clipboard or focus changed"
                );
                d.keyboard(&target, Keys::Chord(&[VK_CONTROL, b'V' as u16]))?;
                d.wait(300)
            })();
            let clip =
                Open::acquire().context("Cannot restore clipboard. Observe before retrying.")?;
            ensure!(
                seq != 0 && unsafe { GetClipboardSequenceNumber() } == seq,
                "Clipboard changed; not overwritten. Observe before retrying."
            );
            clip.set(old.as_deref())
                .context("Clipboard restore failed. Observe before retrying.")?;
            sent?;
            Ok(json!({"sent":true,"typeMethod":"paste"}))
        }
    }
}
