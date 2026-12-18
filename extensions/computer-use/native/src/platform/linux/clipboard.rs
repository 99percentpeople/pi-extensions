//! An X selection is a live owner, not a server-side string. Keep its X
//! connection in the PI1 worker, never a detached process on the user's host.
use super::*;
use crate::protocol::{ClipboardOp, check_text};
use std::{
    thread,
    time::{Duration, Instant},
};
use x11rb::{
    protocol::{Event, xfixes},
    wrapper::ConnectionExt,
};

struct Selection {
    c: RustConnection,
    window: u32,
    selection: u32,
    utf8: u32,
    targets: u32,
    plain: u32,
}
impl Selection {
    fn new() -> Result<Self> {
        let (c, n) = x11rb::connect(None)?;
        let window = c.generate_id()?;
        x::create_window(
            &c,
            0,
            window,
            c.setup().roots[n].root,
            0,
            0,
            1,
            1,
            0,
            x::WindowClass::INPUT_ONLY,
            0,
            &Default::default(),
        )?
        .check()?;
        let intern = |name| -> Result<u32> { Ok(x::intern_atom(&c, false, name)?.reply()?.atom) };
        Ok(Self {
            window,
            selection: intern(b"CLIPBOARD")?,
            utf8: intern(b"UTF8_STRING")?,
            targets: intern(b"TARGETS")?,
            plain: intern(b"text/plain;charset=utf-8")?,
            c,
        })
    }
    fn owner(&self) -> Result<u32> {
        Ok(x::get_selection_owner(&self.c, self.selection)?
            .reply()?
            .owner)
    }
    fn request(
        &self,
        d: &Desktop,
        target: u32,
        kind: u32,
        owner: u32,
    ) -> Result<x::GetPropertyReply> {
        ensure!(owner != 0, "Clipboard is empty");
        x::convert_selection(
            &self.c,
            self.window,
            self.selection,
            target,
            self.selection,
            0u32,
        )?
        .check()?;
        let until = Instant::now() + Duration::from_secs(2);
        while Instant::now() < until {
            d.live()?;
            if let Some(Event::SelectionNotify(e)) = self.c.poll_for_event()? {
                ensure!(
                    e.requestor == self.window
                        && e.selection == self.selection
                        && e.target == target
                        && e.property == self.selection
                        && owner == self.owner()?,
                    "No stable clipboard of the requested format"
                );
                let data = x::get_property(
                    &self.c,
                    true,
                    self.window,
                    self.selection,
                    kind,
                    0,
                    if target == self.targets { 512 } else { 16384 },
                )?
                .reply()?;
                ensure!(
                    data.type_ == kind && data.bytes_after == 0 && self.owner()? == owner,
                    "Unsupported or oversized clipboard"
                );
                return Ok(data);
            }
            thread::sleep(Duration::from_millis(5));
        }
        bail!("Clipboard timed out")
    }
    fn read(&self, d: &Desktop) -> Result<String> {
        let data = self.request(d, self.utf8, self.utf8, self.owner()?)?;
        ensure!(data.format == 8, "Invalid clipboard format");
        let text = std::str::from_utf8(&data.value).context("Invalid UTF-8 clipboard")?;
        check_text(text, true)?;
        Ok(text.to_owned())
    }
    fn status(&self, d: &Desktop) -> Result<Value> {
        let owner = self.owner()?;
        if owner == 0 {
            return Ok(json!({"empty":true,"hasText":false,"hasImage":false,"hasFiles":false}));
        }
        let data = self.request(d, self.targets, AtomEnum::ATOM.into(), owner)?;
        let ids: Vec<_> = data
            .value32()
            .context("Invalid clipboard formats")?
            .collect();
        // Match fixed atom IDs, never disclose application-defined names.
        let has = |names: &[&str]| -> Result<bool> {
            for name in names {
                let id = x::intern_atom(&self.c, true, name.as_bytes())?
                    .reply()?
                    .atom;
                if id != 0 && ids.contains(&id) {
                    return Ok(true);
                }
            }
            Ok(false)
        };
        Ok(json!({"empty":false,
            "hasText":ids.contains(&self.utf8) || ids.contains(&self.plain) || has(&["STRING", "TEXT", "text/plain"] )?,
            "hasImage":has(&["image/png", "image/jpeg", "image/bmp", "image/tiff", "image/gif", "image/webp"] )?,
            "hasFiles":has(&["text/uri-list", "x-special/gnome-copied-files"] )?}))
    }
    fn claim(&self, empty: bool) -> Result<()> {
        // Check and claim without allowing another X client to interleave.
        x::grab_server(&self.c)?.check()?;
        let result = (|| -> Result<()> {
            ensure!(
                !empty || self.owner()? == 0,
                "X11 temporary paste requires an empty clipboard"
            );
            x::set_selection_owner(&self.c, self.window, self.selection, 0u32)?.check()?;
            ensure!(self.owner()? == self.window, "Cannot own clipboard");
            Ok(())
        })();
        x::ungrab_server(&self.c)?.check()?;
        result
    }
    fn serve(&self, text: &str, temporary: Option<&Desktop>, lease: Option<PathBuf>) -> Result<()> {
        let until = Instant::now() + Duration::from_secs(2);
        loop {
            if let Some(d) = temporary {
                d.live()?;
                ensure!(
                    Instant::now() < until,
                    "Paste not confirmed. Observe before retrying."
                );
            }
            if let Some(dir) = &lease {
                ensure!(is_live(dir), "Control stopped");
            }
            match self.c.poll_for_event()? {
                Some(Event::SelectionClear(_)) => {
                    ensure!(temporary.is_none(), "Clipboard changed during paste");
                    return Ok(());
                }
                Some(Event::SelectionRequest(e))
                    if e.selection == self.selection
                        && e.owner == self.window
                        && e.requestor != 0 =>
                {
                    let property = if e.property == 0 {
                        e.target
                    } else {
                        e.property
                    };
                    let data = e.target == self.utf8 || e.target == self.plain;
                    let supported = if data {
                        self.c
                            .change_property8(
                                x::PropMode::REPLACE,
                                e.requestor,
                                property,
                                e.target,
                                text.as_bytes(),
                            )?
                            .check()?;
                        true
                    } else if e.target == self.targets {
                        self.c
                            .change_property32(
                                x::PropMode::REPLACE,
                                e.requestor,
                                property,
                                AtomEnum::ATOM,
                                &[self.utf8, self.plain, self.targets],
                            )?
                            .check()?;
                        true
                    } else {
                        false
                    };
                    let reply = x::SelectionNotifyEvent {
                        response_type: x::SELECTION_NOTIFY_EVENT,
                        sequence: 0,
                        time: e.time,
                        requestor: e.requestor,
                        selection: e.selection,
                        target: e.target,
                        property: if supported { property } else { 0 },
                    };
                    x::send_event(&self.c, false, e.requestor, x::EventMask::NO_EVENT, reply)?
                        .check()?;
                    if data && temporary.is_some() {
                        return Ok(());
                    }
                }
                None => thread::sleep(Duration::from_millis(if temporary.is_some() {
                    3
                } else {
                    20
                })),
                _ => (),
            }
        }
    }
}
pub(super) fn temporary(
    d: &Desktop,
    text: &str,
    pin: Option<&str>,
    guard: Option<&Window>,
) -> Result<Value> {
    check_text(text, false)?;
    let s = Selection::new()?;
    let (w, id) = d.focus()?;
    let field = d.check_editable(&w)?;
    let identity = field.identity(&id);
    ensure!(
        guard.is_none_or(|expected| *expected == w) && pin.is_none_or(|p| p == identity),
        "Focus changed. Run focus again."
    );
    d.live()?;
    s.claim(true)?;
    d.clipboard_shortcut(&w, identity, false, || {
        field.check()?;
        ensure!(s.owner()? == s.window, "Clipboard changed");
        Ok(())
    })?;
    s.serve(text, Some(d), None)?;
    Ok(json!({"sent":true,"typeMethod":"paste"}))
}

pub(super) fn run(d: &Desktop, op: &ClipboardOp, serve: bool) -> Result<Value> {
    if let ClipboardOp::Paste { text, focus_id } = op {
        return temporary(d, text, Some(focus_id), None);
    }
    let s = Selection::new()?;
    match op {
        ClipboardOp::Read => Ok(json!({"text":s.read(d)?})),
        ClipboardOp::Write { text } => {
            ensure!(serve, "X11 clipboard write requires a persistent worker");
            check_text(text, true)?;
            let text = text.clone();
            let lease = d.lease.clone();
            d.live()?;
            s.claim(false)?;
            thread::Builder::new()
                .name("clipboard".into())
                .spawn(move || {
                    let _ = s.serve(&text, None, lease);
                })?;
            Ok(json!({"written":true,"sessionOnly":true}))
        }
        ClipboardOp::Paste { .. } => unreachable!(),
        ClipboardOp::Status => s.status(d),
        ClipboardOp::Clear => {
            d.live()?;
            x::set_selection_owner(&s.c, 0u32, s.selection, 0u32)?.check()?;
            ensure!(s.owner()? == 0, "Clipboard changed; clear not confirmed");
            Ok(json!({"cleared":true}))
        }
        ClipboardOp::Copy { focus_id } | ClipboardOp::PasteCurrent { focus_id } => {
            let copy = matches!(op, ClipboardOp::Copy { .. });
            // Even a repeated copy in the same app can keep the same owner XID.
            xfixes::query_version(&s.c, 5, 0)?.reply()?;
            xfixes::select_selection_input(
                &s.c,
                s.window,
                s.selection,
                xfixes::SelectionEventMask::SET_SELECTION_OWNER,
            )?
            .check()?;
            let before = s.owner()?;
            ensure!(copy || before != 0, "Clipboard is empty");
            ensure!(
                focus_id.contains(":atspi:"),
                "Cannot confirm non-password editable focus with AT-SPI"
            );
            let (w, _) = d.focus()?;
            d.clipboard_shortcut(&w, focus_id.clone(), copy, || {
                ensure!(
                    s.owner()? == before && s.c.poll_for_event()?.is_none(),
                    "Clipboard changed"
                );
                Ok(())
            })?;
            if copy {
                crate::plan::observe_copy(|| {
                    d.live()?;
                    Ok(
                        matches!(s.c.poll_for_event()?, Some(Event::XfixesSelectionNotify(e))
                        if e.selection == s.selection && e.owner != 0 && e.owner == s.owner()?),
                    )
                })
            } else {
                Ok(json!({"sent":true}))
            }
        }
    }
}
