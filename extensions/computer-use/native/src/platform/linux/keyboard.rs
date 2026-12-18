use super::Input;
use crate::protocol::Step;
use anyhow::{Context, Result, bail, ensure};
use std::fs;
use x11rb::{connection::Connection, protocol::xproto as x, rust_connection::RustConnection};
use xkeysym::{Keysym, key};

fn modifier(name: &str) -> Result<u32> {
    Ok(match name {
        "shift" => key::Shift_L,
        "ctrl" => key::Control_L,
        "alt" => key::Alt_L,
        "Super_L" => key::Super_L,
        _ => bail!("Unknown X11 modifier"),
    })
}

pub(super) fn chord(value: &str) -> Result<Vec<u32>> {
    let mut names = value.split('+');
    let last = names.next_back().context("Missing key")?;
    let sym = match last {
        "Return" => key::Return,
        "Escape" => key::Escape,
        "Tab" => key::Tab,
        "space" => key::space,
        "BackSpace" => key::BackSpace,
        "Delete" => key::Delete,
        "Left" => key::Left,
        "Right" => key::Right,
        "Up" => key::Up,
        "Down" => key::Down,
        "Home" => key::Home,
        "End" => key::End,
        "Page_Up" => key::Page_Up,
        "Page_Down" => key::Page_Down,
        "minus" => key::minus,
        "equal" => key::equal,
        "slash" => key::slash,
        "bracketleft" => key::bracketleft,
        "bracketright" => key::bracketright,
        "period" => key::period,
        "comma" => key::comma,
        name if name.len() == 1 && name.as_bytes()[0].is_ascii_alphanumeric() => {
            u32::from(name.as_bytes()[0])
        }
        name if name.starts_with('F') => {
            let n = name[1..].parse::<u32>()?;
            ensure!((1..=12).contains(&n), "Unsupported function key");
            key::F1 + n - 1
        }
        _ => bail!("Unsupported X11 key"),
    };
    let mut symbols = Vec::new();
    for name in names {
        let m = modifier(name)?;
        ensure!(!symbols.contains(&m), "Duplicate modifier");
        symbols.push(m);
    }
    symbols.push(sym);
    Ok(symbols)
}

struct Keymap<'a> {
    conn: &'a RustConnection,
    first: u8,
    map: x::GetKeyboardMappingReply,
    temporary: Vec<(u32, u8)>,
}

impl<'a> Keymap<'a> {
    fn read(conn: &'a RustConnection) -> Result<Self> {
        let first = conn.setup().min_keycode;
        let count = conn.setup().max_keycode - first + 1;
        let map = x::get_keyboard_mapping(conn, first, count)?.reply()?;
        ensure!(map.keysyms_per_keycode > 0, "Empty X11 keyboard map");
        let result = Self {
            conn,
            first,
            map,
            temporary: vec![],
        };
        let state = x::query_keymap(conn)?.reply()?.keys;
        for (code, row) in result.rows() {
            if Keysym::new(row[0]).is_modifier_key()
                && state[(code / 8) as usize] & (1 << (code % 8)) != 0
            {
                bail!("Release held modifiers before input");
            }
        }
        Ok(result)
    }

    fn rows(&self) -> impl Iterator<Item = (u8, &[u32])> {
        (self.first..=u8::MAX).zip(
            self.map
                .keysyms
                .chunks_exact(self.map.keysyms_per_keycode.into()),
        )
    }

    fn code(&self, symbol: u32) -> Result<u8> {
        self.rows()
            .find(|(_, row)| row[0] == symbol)
            .map(|(code, _)| code)
            .context("Key unavailable on this X11 keyboard")
    }

    // Keep a distinct unused keycode for each missing character until clients
    // have processed this batch. Never change an existing key assignment.
    fn character(&mut self, ch: char) -> Result<Option<Vec<u8>>> {
        let sym = if ch == '\n' {
            key::Return
        } else {
            Keysym::from_char(ch).raw()
        };
        if let Ok(code) = self.code(sym) {
            return Ok(Some(vec![code]));
        }
        if let Some((code, _)) = self.rows().find(|(_, row)| row.get(1) == Some(&sym)) {
            return Ok(Some(vec![self.code(key::Shift_L)?, code]));
        }
        if let Some((_, code)) = self.temporary.iter().find(|(s, _)| *s == sym) {
            return Ok(Some(vec![*code]));
        }
        let slot = self
            .rows()
            .filter(|(_, row)| row.iter().all(|&s| s == 0))
            .nth(self.temporary.len());
        let Some((code, _)) = slot else {
            ensure!(
                !self.temporary.is_empty(),
                "No unused X11 keycodes for Unicode input"
            );
            return Ok(None);
        };
        x::change_keyboard_mapping(self.conn, 1, code, 1, &[sym])?.check()?;
        self.temporary.push((sym, code));
        Ok(Some(vec![code]))
    }

    fn restore(&mut self) -> Result<()> {
        while let Some(&(_, code)) = self.temporary.last() {
            x::change_keyboard_mapping(self.conn, 1, code, 1, &[0])?.check()?;
            self.temporary.pop();
        }
        Ok(())
    }
}

impl Drop for Keymap<'_> {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

impl Input<'_> {
    fn press_keys(&mut self, codes: &[u8]) -> Result<()> {
        for &code in codes {
            self.send(x::KEY_PRESS_EVENT, code, 0, 0)?;
            self.keys.push(code);
        }
        Ok(())
    }

    pub(super) fn modifiers(&mut self, names: &[String]) -> Result<()> {
        let map = Keymap::read(&self.desktop.conn)?;
        let codes = names
            .iter()
            .map(|name| map.code(modifier(name)?))
            .collect::<Result<Vec<_>>>()?;
        self.press_keys(&codes)
    }

    fn verify_focus(&self, expected: &str) -> Result<()> {
        self.desktop.live()?;
        let (window, id) = self.desktop.focus()?;
        ensure!(
            id == expected && self.guard.is_none_or(|w| w.id == window.id),
            "Focus changed. Run focus again."
        );
        Ok(())
    }

    pub(super) fn keyboard(
        &mut self,
        step: &Step,
        before_key: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        let given = match step {
            Step::Key { focus_id, .. } | Step::Type { focus_id, .. } => focus_id,
            _ => unreachable!(),
        };
        let (window, expected) = self.desktop.focus()?;
        if let Some(id) = given {
            ensure!(
                id.split_once(":atspi:").map_or(id.as_str(), |v| v.0) == expected,
                "Focus changed. Run focus again."
            );
        }
        self.verify_focus(&expected)?;
        let mut map = Keymap::read(&self.desktop.conn)?;
        match step {
            Step::Key { chord: spec, .. } => {
                if let Some(id) = given
                    && id.contains(":atspi:")
                {
                    ensure!(
                        self.desktop.check_editable(&window)?.identity(&expected) == *id,
                        "Focus changed. Run focus again."
                    );
                }
                let symbols = chord(&spec.x11)?;
                let codes = symbols
                    .iter()
                    .map(|&s| map.code(s))
                    .collect::<Result<Vec<_>>>()?;
                // The HUD polls the same keyboard state. Mark our own Escape
                // only for the duration of this synthetic press.
                let marker = self
                    .desktop
                    .lease
                    .as_ref()
                    .filter(|_| symbols.last() == Some(&key::Escape))
                    .map(|dir| dir.join("sending-escape"));
                before_key()?;
                self.verify_focus(&expected)?;
                if let Some(file) = &marker {
                    fs::File::create_new(file)?;
                }
                let sent = self.press_keys(&codes).and_then(|_| self.wait(12));
                let released = self.release();
                if let Some(file) = marker {
                    fs::remove_file(file)?;
                }
                released?;
                sent?;
            }
            Step::Type {
                text,
                type_delay_ms,
                ..
            } => {
                let field = self.desktop.check_editable(&window)?;
                ensure!(
                    given
                        .as_ref()
                        .is_none_or(|id| *id == field.identity(&expected)),
                    "Focus changed. Run focus again."
                );
                let delay = type_delay_ms.unwrap_or(6);
                let mut chars = text.chars().peekable();
                while chars.peek().is_some() {
                    self.verify_focus(&expected)?;
                    let mut batch = vec![];
                    for _ in 0..(200 / delay.max(1)).clamp(1, 32) {
                        let Some(&ch) = chars.peek() else { break };
                        let Some(codes) = map.character(ch)? else {
                            break;
                        };
                        batch.push((ch, codes));
                        chars.next();
                        if ch == '\n' {
                            break;
                        }
                    }
                    // A checked X request confirms the server-side mapping, not
                    // that Chromium has consumed its XKB notification yet.
                    if !map.temporary.is_empty() {
                        self.wait(40)?;
                    }
                    for (ch, codes) in batch {
                        field.check()?;
                        self.verify_focus(&expected)?;
                        self.press_keys(&codes)?;
                        self.release()?;
                        if ch == '\n' {
                            self.wait(delay.max(50))?;
                        } else {
                            self.wait(delay)?;
                        }
                    }
                    if !map.temporary.is_empty() {
                        self.wait(50)?;
                        map.restore()?;
                    }
                }
            }
            _ => unreachable!(),
        }
        Ok(())
    }
}
