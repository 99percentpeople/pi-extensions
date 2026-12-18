use super::{Kind, classify, replace};
use crate::platform::{Desktop, focus, wide};
use anyhow::{Context, Result, ensure};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::{Controls::*, Input::KeyboardAndMouse::IsWindowEnabled, WindowsAndMessaging::*},
};

struct Editor(HWND);
impl Editor {
    // Pointer-bearing messages below WM_USER are marshalled by Windows. No
    // asynchronous pointers, custom app messages, or target memory access.
    fn message(&self, msg: u32, w: usize, l: isize) -> Result<usize> {
        let mut result = 0;
        let ok = unsafe {
            SendMessageTimeoutW(
                self.0,
                msg,
                w,
                l,
                SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT | SMTO_BLOCK,
                1000,
                &mut result,
            )
        };
        ensure!(ok != 0, "Editor did not respond");
        Ok(result)
    }

    fn selection(&self) -> Result<(u32, u32)> {
        // The packed return value loses positions beyond 65535.
        let (mut start, mut end) = (u32::MAX, u32::MAX);
        self.message(
            EM_GETSEL,
            std::ptr::from_mut(&mut start) as usize,
            std::ptr::from_mut(&mut end) as isize,
        )?;
        ensure!(
            start <= end && end != u32::MAX,
            "Cannot identify editor selection"
        );
        Ok((start, end))
    }

    fn kind(&self) -> Result<Option<Kind>> {
        let mut name = [0; 256];
        let n = unsafe { GetClassNameW(self.0, name.as_mut_ptr(), name.len() as i32) };
        ensure!(n > 0, "Cannot identify focused control");
        let style = unsafe { GetWindowLongW(self.0, GWL_STYLE) };
        classify(&wide(&name), style)
    }

    fn edit(
        &self,
        kind: Kind,
        text: &str,
        guard: impl FnOnce((u32, u32)) -> Result<()>,
    ) -> Result<()> {
        ensure!(
            self.message(EM_GETPASSWORDCHAR, 0, 0)? == 0,
            "Cannot type into a protected editor"
        );
        let eol = match kind {
            // RichEdit 2+ addresses a paragraph break as one CR. Standard
            // Edit defaults to CRLF; newer Notepad also supports LF/CR files.
            Kind::RichEdit => "\r",
            Kind::Edit if text.contains('\n') => {
                match self.message(EM_GETENDOFLINE, 0, 0)? as i32 {
                    EC_ENDOFLINE_LF => "\n",
                    EC_ENDOFLINE_CR => "\r",
                    _ => "\r\n",
                }
            }
            Kind::Edit => "\r\n",
        };
        let length = self.message(WM_GETTEXTLENGTH, 0, 0)?.try_into()?;
        let limit = self.message(EM_GETLIMITTEXT, 0, 0)? as u32;
        let selection = self.selection()?;
        replace(text, eol, length, limit, selection, |wide| {
            guard(selection)?;
            // TRUE preserves Undo. A timeout may follow a successful edit:
            // never switch to key injection once this call has been attempted.
            self.message(EM_REPLACESEL, 1, wide.as_ptr() as isize)
                .context("Insertion uncertain. Observe before retrying.")?;
            self.selection()
                .context("Cannot check insertion. Observe before retrying.")
        })
    }
}

pub(in crate::platform) fn available(target: &focus::Focus) -> bool {
    !target.protected()
        && unsafe { IsWindowUnicode(target.handles.1) } != 0
        && Editor(target.handles.1)
            .kind()
            .is_ok_and(|kind| kind.is_some())
}

/// False only means an ineligible control, before any mutation. Never target
/// a document found by title, an unfocused sibling, or an arbitrary HWND.
pub(in crate::platform) fn insert(
    desktop: &Desktop,
    target: &focus::Focus,
    text: &str,
    verify: bool,
) -> Result<bool> {
    let (root, hwnd) = target.handles;
    let editor = Editor(hwnd);
    let Some(kind) = editor.kind()? else {
        return Ok(false);
    };
    if unsafe { IsWindowUnicode(hwnd) } == 0 {
        return Ok(false);
    }
    let check = || -> Result<()> {
        let (mut parent_pid, mut pid) = (0, 0);
        ensure!(
            unsafe {
                GetAncestor(hwnd, GA_ROOT) == root
                    && GetWindowThreadProcessId(root, &mut parent_pid) != 0
                    && GetWindowThreadProcessId(hwnd, &mut pid) != 0
                    && pid == parent_pid
                    && pid != std::process::id()
                    && IsWindowVisible(hwnd) != 0
                    && IsWindowEnabled(hwnd) != 0
            },
            "Cannot confirm focused editor"
        );
        desktop.check_keyboard(target)
    };
    check()?;
    let mut start = 0;
    if verify {
        ensure!(
            editor
                .message(WM_GETTEXTLENGTH, 0, 0)?
                .saturating_add(text.encode_utf16().count() * 2)
                < 65536,
            "Document too large to verify"
        );
    }
    editor.edit(kind, text, |selection| {
        start = selection.0 as usize;
        // All preflight messages can block. Revalidate the UIA identity,
        // protection, active session, actual child focus and lease at commit.
        let current = focus::read()?;
        ensure!(
            current.focus_id == target.focus_id
                && !current.protected()
                && editor.kind()? == Some(kind)
                && editor.selection()? == selection,
            "Editor changed. Run focus again."
        );
        check()
    })?;
    if verify {
        let inspect = || -> Result<bool> {
            let current = focus::read()?;
            ensure!(
                current.focus_id == target.focus_id
                    && !current.protected()
                    && editor.kind()? == Some(kind)
                    && editor.message(EM_GETPASSWORDCHAR, 0, 0)? == 0,
                "Editor changed"
            );
            check()?;
            // Only the explicit verification path ever reads this bounded
            // non-password buffer. Compare locally; never return text or hashes.
            let mut buf = vec![0u16; 65536];
            let n = editor.message(WM_GETTEXT, buf.len(), buf.as_mut_ptr() as isize)?;
            ensure!(n < buf.len(), "Invalid editor response");
            let value = String::from_utf16(&buf[..n])?;
            let (value, expected) = if kind == Kind::RichEdit {
                (
                    value.replace("\r\n", "\n").replace('\r', "\n"),
                    text.to_owned(),
                )
            } else {
                let eol = match editor.message(EM_GETENDOFLINE, 0, 0)? as i32 {
                    EC_ENDOFLINE_LF => "\n",
                    EC_ENDOFLINE_CR => "\r",
                    _ => "\r\n",
                };
                (value, text.replace('\n', eol))
            };
            Ok(value
                .encode_utf16()
                .skip(start)
                .take(expected.encode_utf16().count())
                .eq(expected.encode_utf16()))
        };
        ensure!(
            inspect().unwrap_or(false),
            "Text sent but verification failed. Observe before retrying."
        );
    }
    Ok(true)
}

#[cfg(test)]
#[test]
fn hidden_native_controls_replace_only_the_selection_and_support_undo() -> Result<()> {
    use std::ptr::{null, null_mut};
    use windows_sys::{
        Win32::{Foundation::FreeLibrary, System::LibraryLoader::*},
        core::w,
    };
    // Only touch controls created by this test. No focus, desktop input,
    // clipboard, or reading any other window's contents.
    struct Hidden(HWND);
    impl Drop for Hidden {
        fn drop(&mut self) {
            unsafe {
                DestroyWindow(self.0);
            }
        }
    }
    let library =
        unsafe { LoadLibraryExW(w!("msftedit.dll"), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
    assert!(!library.is_null());
    for (class, kind) in [
        (w!("EDIT"), Kind::Edit),
        (w!("RICHEDIT50W"), Kind::RichEdit),
    ] {
        let window = Hidden(unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE,
                class,
                null(),
                // The fixture inserts 50 lines into a 200px viewport. Without
                // vertical scrolling EDIT can reject lines beyond the viewport.
                WS_POPUP | (ES_MULTILINE | ES_AUTOVSCROLL) as u32,
                0,
                0,
                300,
                200,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            )
        });
        assert!(!window.0.is_null());
        let editor = Editor(window.0);
        assert_eq!(editor.kind()?, Some(kind));
        let read_fixture = || {
            let mut buf = [0; 2048];
            unsafe {
                GetWindowTextW(window.0, buf.as_mut_ptr(), buf.len() as i32);
            }
            wide(&buf).replace("\r\n", "\n").replace('\r', "\n")
        };
        assert_ne!(unsafe { SetWindowTextW(window.0, w!("[replace]")) }, 0);
        editor.message(EM_SETSEL, 1, 8)?;
        let text = "中文，English１２。😀\n".repeat(50);
        let aborted = editor.edit(kind, &text, |_| anyhow::bail!("Focus changed"));
        assert!(aborted.is_err());
        assert_eq!(read_fixture(), "[replace]");
        editor
            .edit(kind, &text, |selection| {
                assert_eq!(selection, (1, 8));
                Ok(())
            })
            .with_context(|| {
                format!(
                    "{kind:?} fixture selection after edit: {:?}",
                    editor.selection()
                )
            })?;
        assert_eq!(read_fixture(), format!("[{text}]"));
        assert_ne!(editor.message(EM_UNDO, 0, 0)?, 0);
        assert_eq!(read_fixture(), "[replace]");
    }
    unsafe {
        FreeLibrary(library);
    }
    Ok(())
}
