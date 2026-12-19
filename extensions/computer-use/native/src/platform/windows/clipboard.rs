use super::{Desktop, focus};
use crate::{
    protocol::{ClipboardOp, check_text},
    windows_keys::Keys,
    windows_paste::{self as paste, Locked},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    ptr::{null, null_mut},
    thread,
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::*,
        System::{
            DataExchange::*,
            Memory::*,
            Ole::{
                CF_BITMAP, CF_DIB, CF_DIBV5, CF_HDROP, CF_LOCALE, CF_OEMTEXT, CF_TEXT,
                CF_UNICODETEXT, OleDuplicateData,
            },
        },
        UI::{Input::KeyboardAndMouse::VK_CONTROL, WindowsAndMessaging::*},
    },
    core::w,
};

const MAX_FORMATS: usize = 16;
const MAX_BYTES: usize = 4 * 1024 * 1024;

// The window must outlive every open/close pair in a paste transaction.
struct Owner(HWND);
impl Drop for Owner {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.0);
        }
    }
}
impl Owner {
    fn new() -> Result<Self> {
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
            Ok(Self(hwnd))
        }
    }
    fn open(&self) -> Result<Open<'_>> {
        // A clipboard listener or the receiving app can briefly hold the lock.
        let deadline = Instant::now() + Duration::from_millis(500);
        while unsafe { OpenClipboard(self.0) } == 0 {
            ensure!(Instant::now() < deadline, "Clipboard is busy");
            thread::sleep(Duration::from_millis(10));
        }
        Ok(Open { _owner: self })
    }
    fn version(&self) -> Option<u32> {
        let version = unsafe { GetClipboardSequenceNumber() };
        (unsafe { GetClipboardOwner() } == self.0).then_some(version)
    }
}

struct Open<'a> {
    _owner: &'a Owner,
}
impl Drop for Open<'_> {
    fn drop(&mut self) {
        unsafe {
            CloseClipboard();
        }
    }
}

// Every backup is already in movable memory before EmptyClipboard. Ownership
// passes to Windows only after a successful SetClipboardData.
struct Block(u32, HGLOBAL);
impl Drop for Block {
    fn drop(&mut self) {
        unsafe {
            GlobalFree(self.1);
        }
    }
}
impl Block {
    fn text(text: &str) -> Result<Self> {
        let data: Vec<_> = text.encode_utf16().chain([0]).collect();
        unsafe {
            let handle = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, data.len() * 2);
            ensure!(!handle.is_null(), "Cannot allocate clipboard data");
            let block = Self(CF_UNICODETEXT.into(), handle);
            let p = GlobalLock(handle).cast::<u16>();
            ensure!(!p.is_null(), "Cannot lock clipboard data");
            std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
            GlobalUnlock(handle);
            Ok(block)
        }
    }
}

impl Open<'_> {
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
    fn formats(&self) -> Result<Vec<u16>> {
        let mut ids = Vec::new();
        let mut id = 0;
        loop {
            unsafe {
                SetLastError(0);
                id = EnumClipboardFormats(id);
            }
            if id == 0 {
                ensure!(
                    unsafe { GetLastError() } == 0,
                    "Cannot enumerate clipboard formats"
                );
                return Ok(ids);
            }
            let format = u16::try_from(id)?;
            let supported = match format {
                CF_TEXT | CF_UNICODETEXT | CF_LOCALE | CF_OEMTEXT => true,
                0xc000..=0xffff => {
                    let mut name = [0u16; 256];
                    let n = unsafe {
                        GetClipboardFormatNameW(id, name.as_mut_ptr(), name.len() as i32)
                    };
                    n > 0 && paste::registered_text(&super::wide(&name))
                }
                _ => false,
            };
            ensure!(
                supported && ids.len() < MAX_FORMATS,
                "Cannot preserve this clipboard format. Clipboard unchanged; use native typing in a supported editor."
            );
            ids.push(format);
        }
    }
}
impl Locked for Open<'_> {
    type Block = Block;
    fn snapshot(&self) -> Result<Vec<Block>> {
        let ids = self.formats()?;
        let mut blocks = Vec::with_capacity(ids.len());
        let mut remaining = MAX_BYTES;
        for &format in &ids {
            unsafe {
                let h = GetClipboardData(format.into());
                ensure!(
                    !h.is_null(),
                    "Cannot preserve clipboard data; clipboard unchanged"
                );
                let size = GlobalSize(h);
                ensure!(
                    size > 0 && size <= remaining,
                    "Unsupported clipboard size; clipboard unchanged"
                );
                remaining -= size;
                let copy = OleDuplicateData(h, format, GMEM_MOVEABLE);
                ensure!(
                    !copy.is_null(),
                    "Cannot back up clipboard; clipboard unchanged"
                );
                blocks.push(Block(format.into(), copy));
            }
        }
        // A delayed renderer may have published more formats during GetClipboardData.
        ensure!(
            self.formats()? == ids,
            "Clipboard formats changed while making a backup"
        );
        Ok(blocks)
    }
    fn clear(&self) -> Result<()> {
        ensure!(unsafe { EmptyClipboard() } != 0, "Cannot clear clipboard");
        Ok(())
    }
    fn put(&self, block: Block) -> Result<()> {
        ensure!(
            !unsafe { SetClipboardData(block.0, block.1) }.is_null(),
            "Cannot write clipboard"
        );
        std::mem::forget(block);
        Ok(())
    }
}

pub(super) fn run(d: &Desktop, op: &ClipboardOp) -> Result<Value> {
    let owner = Owner::new()?;
    match op {
        ClipboardOp::Status => {
            let _open = owner.open()?;
            let available = |id: u16| unsafe { IsClipboardFormatAvailable(id.into()) != 0 };
            Ok(json!({"empty": unsafe { CountClipboardFormats() } == 0,
                "hasText": ([CF_UNICODETEXT, CF_TEXT, CF_OEMTEXT].into_iter().any(available)),
                "hasImage": ([CF_DIB, CF_DIBV5, CF_BITMAP].into_iter().any(available)),
                "hasFiles": available(CF_HDROP)}))
        }
        ClipboardOp::Clear => {
            let clip = owner.open()?;
            d.live()?;
            clip.clear()?;
            Ok(json!({"cleared":true}))
        }
        ClipboardOp::Copy { focus_id } | ClipboardOp::PasteCurrent { focus_id } => {
            let copy = matches!(op, ClipboardOp::Copy { .. });
            let before = unsafe { GetClipboardSequenceNumber() };
            if !copy {
                let _open = owner.open()?;
                ensure!(unsafe { CountClipboardFormats() } > 0, "Clipboard is empty");
            }
            let target = focus::read()?;
            ensure!(
                target.focus_id == *focus_id && !target.protected() && target.has_runtime_id,
                "Focus changed or protected field"
            );
            ensure!(
                (copy || before != 0) && unsafe { GetClipboardSequenceNumber() } == before,
                "Clipboard changed"
            );
            let key = if copy { b'C' } else { b'V' };
            d.keyboard(&target, Keys::Chord(&[VK_CONTROL, key.into()]))?;
            if copy {
                crate::plan::observe_copy(|| {
                    d.live()?;
                    let now = unsafe { GetClipboardSequenceNumber() };
                    Ok(now != 0 && now != before && unsafe { CountClipboardFormats() } > 0)
                })
            } else {
                Ok(json!({"sent":true}))
            }
        }
        ClipboardOp::Read => Ok(json!({"text":owner.open()?.read()?})),
        ClipboardOp::Write { text } => {
            check_text(text, true)?;
            let block = Block::text(text)?;
            let clip = owner.open()?;
            d.live()?;
            clip.clear()?;
            clip.put(block)?;
            Ok(json!({"written":true}))
        }
        ClipboardOp::Paste { text, focus_id } => {
            check_text(text, false)?;
            let target = focus::read()?;
            ensure!(
                target.accepts_text() && target.focus_id == *focus_id,
                "Focus changed or no verified text field. No text sent."
            );
            paste::temporary(
                || owner.open(),
                || owner.version(),
                Block::text(&text.replace('\n', "\r\n"))?,
                || d.check_keyboard(&target),
                || {
                    d.live()?;
                    let current = focus::read()?;
                    ensure!(
                        current.accepts_text() && current.focus_id == *focus_id,
                        "Focus changed or no verified text field. No text sent."
                    );
                    Ok(())
                },
                || {
                    d.keyboard(&target, Keys::Chord(&[VK_CONTROL, b'V' as u16]))?;
                    d.wait(300)
                },
            )?;
            Ok(json!({"sent":true,"typeMethod":"paste"}))
        }
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires an isolated Windows desktop with an empty clipboard"]
fn native_clipboard_round_trip() -> Result<()> {
    // Exercise the actual clipboard locks, synthesized formats and ownership
    // without sending any keys. Refuse a nonempty clipboard even when opted in.
    let original = Owner::new()?;
    let rtf = unsafe { RegisterClipboardFormatW(w!("Rich Text Format")) };
    ensure!(rtf != 0, "Cannot register RTF");
    let rich = b"{\\rtf1 fixture}\0";
    {
        let clip = original.open()?;
        ensure!(
            clip.formats()?.is_empty(),
            "Test requires an empty clipboard"
        );
        let plain = Block::text("original")?;
        let handle = unsafe { GlobalAlloc(GMEM_MOVEABLE, rich.len()) };
        ensure!(!handle.is_null(), "Cannot allocate RTF");
        let block = Block(rtf, handle);
        unsafe {
            let ptr = GlobalLock(handle).cast::<u8>();
            ensure!(!ptr.is_null(), "Cannot lock RTF");
            std::ptr::copy_nonoverlapping(rich.as_ptr(), ptr, rich.len());
            GlobalUnlock(handle);
        }
        clip.clear()?;
        clip.put(block)?;
        clip.put(plain)?;
    }
    let owner = Owner::new()?;
    let formats = original.open()?.formats()?;
    assert!(formats.len() > 4);
    paste::temporary(
        || owner.open(),
        || owner.version(),
        Block::text("temporary")?,
        || Ok(()),
        || Ok(()),
        || {
            let clip = original.open()?;
            ensure!(clip.read()? == "temporary", "Wrong temporary text");
            Ok(())
        },
    )?;
    let clip = owner.open()?;
    ensure!(
        owner.version().is_some(),
        "Another writer owns the clipboard"
    );
    assert_eq!(clip.formats()?, formats);
    ensure!(clip.read()? == "original", "Original text not restored");
    unsafe {
        let h = GetClipboardData(rtf);
        ensure!(!h.is_null() && GlobalSize(h) >= rich.len(), "Missing RTF");
        let ptr = GlobalLock(h).cast::<u8>();
        ensure!(!ptr.is_null(), "Cannot lock restored RTF");
        let restored = std::slice::from_raw_parts(ptr, rich.len()) == rich;
        GlobalUnlock(h);
        ensure!(restored, "RTF not restored");
    }
    clip.clear()
}
