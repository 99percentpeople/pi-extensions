mod atspi;
mod capture;
mod clipboard;
mod input;
mod overlay;
mod window;
pub use overlay::overlay;

use crate::protocol::{Action, Rect, Request, Window};
use crate::unix::{is_live, lease_dir};
use anyhow::{Context, Result, bail, ensure};
use rustix::event::{PollFd, PollFlags, poll};
use serde_json::{Value, json};
use std::{
    env,
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
};
use x11rb::{
    connection::Connection,
    protocol::{
        randr,
        xproto::{self as x, AtomEnum, MapState},
        xtest,
    },
    rust_connection::RustConnection,
};

fn check_display(remote: bool, display: &str) -> Result<()> {
    ensure!(
        env::var("XDG_SESSION_TYPE").as_deref() != Ok("wayland")
            && env::var_os("WAYLAND_DISPLAY").is_none_or(|v| v.is_empty()),
        "Native Wayland is unsupported. Use an X11 session (XWayland cannot control the full desktop)."
    );
    ensure!(
        !remote
            || !["localhost:", "127.0.0.1:", "[::1]:"]
                .iter()
                .any(|prefix| display.starts_with(prefix)),
        "Refusing a forwarded X11 display. Use the remote desktop session."
    );
    ensure!(
        !display.is_empty(),
        "No DISPLAY. Run in an authenticated X11 desktop session."
    );
    Ok(())
}

struct Desktop<'a> {
    conn: RustConnection,
    screen: usize,
    root: u32,
    lease: Option<PathBuf>,
    cancelled: &'a AtomicBool,
    watch_pipe: bool,
}

pub fn execute(req: Request, cancelled: &AtomicBool, serve: bool) -> Result<Vec<u8>> {
    check_display(req.remote, &env::var("DISPLAY").unwrap_or_default())?;
    let lease = req.lease.as_deref().map(lease_dir).transpose()?;
    // Each request owns its X resources. Closing this connection also frees any
    // server-side pictures and named pixmaps if a window vanished mid-capture.
    let mut desktop = Desktop::connect(cancelled)?;
    desktop.lease = lease;
    desktop.watch_pipe = serve
        && !matches!(
            req.action,
            Action::Status | Action::Windows | Action::Focus | Action::Screenshot(_)
        );
    desktop.live()?;
    let mut result = match &req.action {
        Action::Status | Action::Windows | Action::Focus => desktop.status(&req.action)?,
        Action::PrepareKeyboard { auto_activate } => {
            let w = req.guard.as_ref().context("Missing keyboard window")?;
            desktop.prepare_keyboard(w, *auto_activate)?;
            let status = desktop.status(&Action::Focus)?;
            ensure!(
                status["focused"]["window"]["id"] == w.id && desktop.focus()?.0 == *w,
                "Focus changed. Run focus again."
            );
            status
        }
        Action::Screenshot(area) => {
            desktop.check_window(req.guard.as_ref())?;
            return desktop.capture(*area);
        }
        Action::Window { op } => {
            desktop.manage(req.guard.as_ref().context("Missing window")?, op)?
        }
        Action::Clipboard { op } => clipboard::run(&desktop, op, serve)?,
        Action::Browser(input) => {
            let w = req.guard.as_ref().context("Select a Chromium window")?;
            crate::browser::act(input, w, cancelled, || {
                desktop.live()?;
                let class = x::get_property(
                    &desktop.conn,
                    false,
                    window_id(w)?,
                    AtomEnum::WM_CLASS,
                    AtomEnum::STRING,
                    0,
                    256,
                )?
                .reply()?;
                let name = class
                    .value
                    .split(|b| *b == 0)
                    .nth(1)
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                ensure!(
                    matches!(
                        &name[..],
                        b"chromium"
                            | b"google-chrome"
                            | b"microsoft-edge"
                            | b"brave-browser"
                            | b"chromium-browser"
                    ) && desktop.focus()?.0 == *w,
                    "Select a foreground Chromium window"
                );
                Ok(())
            })?
        }
        Action::Inspect | Action::Uia { .. } => desktop.controls(&req)?,
        Action::Insert {
            text,
            focus_id,
            verify_text,
        } => desktop.insert(text, focus_id, *verify_text)?,
        Action::Input(_) | Action::Sequence { .. } => {
            let targets = req.targets(|w| desktop.check_window(Some(w)))?;
            let (steps, sequence) = req.input_steps()?;
            desktop.input(steps, targets, &req.monitors, sequence)?
        }
    };
    crate::receiver::after(&req.action, &mut result, || {
        let Some((w, base)) =
            crate::receiver::settle(|| desktop.live(), || desktop.focus().ok(), PartialEq::eq)?
        else {
            return Ok(None);
        };
        let hint = desktop.focus_hint(&w, &base).ok();
        desktop.live()?;
        Ok(hint)
    })?;
    Ok(serde_json::to_vec(&result)?)
}

impl<'a> Desktop<'a> {
    fn connect(cancelled: &'a AtomicBool) -> Result<Self> {
        let (conn, screen) =
            x11rb::connect(None).context("Cannot open authenticated X11 display")?;
        let root = conn.setup().roots[screen].root;
        Ok(Self {
            conn,
            screen,
            root,
            cancelled,
            lease: None,
            watch_pipe: false,
        })
    }

    fn live(&self) -> Result<()> {
        ensure!(
            !self.cancelled.load(Ordering::Relaxed),
            "Computer input cancelled"
        );
        // A non-PTY SSH disconnect can close stdin without sending SIGHUP.
        // Do not wait for the next request or the indicator's 35 s timeout.
        // In once mode stdin EOF is part of normal request framing.
        if self.watch_pipe {
            let stdin = std::io::stdin();
            let mut fds = [PollFd::new(&stdin, PollFlags::RDHUP)];
            ensure!(
                poll(&mut fds, Some(&Default::default()))? == 0,
                "Desktop input pipe closed"
            );
        }
        if let Some(dir) = &self.lease {
            ensure!(is_live(dir), "Computer control stopped");
        }
        Ok(())
    }

    fn cursor(&self) -> Result<(i16, i16)> {
        let p = x::query_pointer(&self.conn, self.root)?.reply()?;
        ensure!(p.same_screen, "Pointer is on another X11 screen");
        Ok((p.root_x, p.root_y))
    }

    fn atom(&self, name: &[u8]) -> Result<u32> {
        Ok(x::intern_atom(&self.conn, true, name)?.reply()?.atom)
    }

    fn property(&self, window: u32, atom: u32, kind: AtomEnum, length: u32) -> Result<Vec<u32>> {
        if atom == 0 {
            return Ok(vec![]);
        }
        let prop = x::get_property(&self.conn, false, window, atom, kind, 0, length)?.reply()?;
        if prop.type_ != u32::from(kind) {
            return Ok(vec![]);
        }
        Ok(prop.value32().into_iter().flatten().collect())
    }

    fn window(&self, id: u32) -> Result<Window> {
        let c = &self.conn;
        let attr = x::get_window_attributes(c, id)?.reply()?;
        ensure!(
            attr.map_state == MapState::VIEWABLE,
            "Window is no longer visible"
        );
        self.window_details(id)
    }
    fn window_details(&self, id: u32) -> Result<Window> {
        let c = &self.conn;
        let geom = x::get_geometry(c, id)?.reply()?;
        let pos = x::translate_coordinates(c, id, self.root, 0, 0)?.reply()?;
        let mut title = String::new();
        for atom in [self.atom(b"_NET_WM_NAME")?, AtomEnum::WM_NAME.into()] {
            if atom == 0 {
                continue;
            }
            let value = x::get_property(c, false, id, atom, AtomEnum::ANY, 0, 240)?.reply()?;
            if value.format == 8 && !value.value.is_empty() {
                title = String::from_utf8_lossy(&value.value)
                    .chars()
                    .take(240)
                    .collect();
                break;
            }
        }
        Ok(Window {
            id: format!("{id:#x}"),
            title,
            bounds: Rect {
                x: pos.dst_x,
                y: pos.dst_y,
                width: geom.width,
                height: geom.height,
            },
        })
    }

    fn check_window(&self, guard: Option<&Window>) -> Result<()> {
        if let Some(guard) = guard {
            let id = window_id(guard)?;
            ensure!(
                self.window(id).is_ok_and(|current| current == *guard),
                "Window changed. Observe again."
            );
        }
        Ok(())
    }

    fn windows(&self) -> Result<Vec<Window>> {
        let mut ids = self.property(
            self.root,
            self.atom(b"_NET_CLIENT_LIST_STACKING")?,
            AtomEnum::WINDOW,
            65536,
        )?;
        let fallback = ids.is_empty();
        if fallback {
            ids = x::query_tree(&self.conn, self.root)?.reply()?.children;
        }
        Ok(ids
            .into_iter()
            .rev()
            .take(150)
            .filter_map(|id| self.window(id).ok())
            .filter(|w| w.title != "Pi Computer Use HUD" && (!fallback || !w.title.is_empty()))
            .collect())
    }

    fn prepare_keyboard(&self, w: &Window, allowed: bool) -> Result<()> {
        crate::plan::activate(
            allowed,
            || {
                self.live()?;
                self.check_window(Some(w))?;
                Ok(self.focus().is_ok_and(|(active, _)| active == *w))
            },
            || {
                self.manage(w, &crate::protocol::WindowOp::Activate)
                    .map(|_| true)
            },
        )
        .map(drop)
    }

    fn focus(&self) -> Result<(Window, String)> {
        let child = x::get_input_focus(&self.conn)?.reply()?.focus;
        let mut owner = child;
        // As in xdotool, associate child controls with their WM_CLASS owner.
        for _ in 0..64 {
            ensure!(owner > 1 && owner != self.root, "No focused X11 window");
            let class = x::get_property(
                &self.conn,
                false,
                owner,
                AtomEnum::WM_CLASS,
                AtomEnum::ANY,
                0,
                1,
            )?
            .reply()?;
            let parent = x::query_tree(&self.conn, owner)?.reply()?.parent;
            if class.type_ != 0 || parent == self.root {
                return Ok((self.window(owner)?, format!("x11:{owner:#x}:{child:x}")));
            }
            owner = parent;
        }
        bail!("Cannot resolve X11 focus owner")
    }

    fn monitors(&self) -> Result<Vec<randr::MonitorInfo>> {
        let c = &self.conn;
        let version = randr::query_version(c, 1, 5)?
            .reply()
            .context("XRandR unavailable")?;
        ensure!(
            (version.major_version, version.minor_version) >= (1, 5),
            "XRandR 1.5 is required"
        );
        let monitors = randr::get_monitors(c, self.root, true)?.reply()?.monitors;
        ensure!(!monitors.is_empty(), "XRandR found no active monitors");
        Ok(monitors)
    }

    fn status(&self, action: &Action) -> Result<Value> {
        let c = &self.conn;
        let monitors = self.monitors()?;
        let has_primary = monitors.iter().any(|m| m.primary);
        let monitors: Vec<_> = monitors
            .iter()
            .enumerate()
            .map(|(i, m)| {
                json!({
                    "id":i.to_string(), "primary":m.primary || (!has_primary && i == 0),
                    "x":m.x, "y":m.y, "width":m.width, "height":m.height
                })
            })
            .collect();
        let (x, y) = self.cursor()?;
        let xtest = xtest::get_version(c, 2, 2).is_ok_and(|cookie| cookie.reply().is_ok());
        let mut result = json!({"monitors":monitors,"cursor":{"x":x,"y":y},"platform":"x11",
            "capture":true,"mouse":xtest,"keyboard":xtest,"focusAvailable":true,"listWindows":true,"uia":false,"controls":"atspi","nativeText":true});
        // In particular, status never reads titles, focus metadata or pixels.
        match action {
            Action::Windows => {
                result["windows"] = json!(self.windows()?);
                result["minimized"] = json!(self.minimized()?);
            }
            Action::Focus => {
                let (window, mut id) = self.focus()?;
                let mut direct = false;
                if let Ok(field) = self.check_editable(&window) {
                    id = field.identity(&id);
                    direct = field.native_insert().unwrap_or(false);
                }
                self.live()?;
                result["focused"] = json!({"window":window,"focusId":id,"nativeInsert":direct});
            }
            _ => {}
        }
        Ok(result)
    }
}

fn window_id(guard: &Window) -> Result<u32> {
    let hex = guard
        .id
        .strip_prefix("0x")
        .context("Invalid X11 window ID")?;
    u32::from_str_radix(hex, 16).context("Invalid X11 window ID")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lease_is_an_opaque_identifier() {
        assert!(lease_dir("0123456789abcdef0123456789abcdef").is_ok());
        assert!(lease_dir("../../../../../../../../../../..").is_err());
        assert!(lease_dir("").is_err());
    }
}
