//! EWMH requests go through the user's window manager; never kill a client.
use super::*;
use crate::protocol::WindowOp;

impl Desktop<'_> {
    pub(super) fn manage(&self, guard: &Window, op: &WindowOp) -> Result<Value> {
        let id = window_id(guard)?;
        let atom = |name: &[u8]| -> Result<u32> {
            let atom = self.atom(name)?;
            ensure!(atom != 0, "Window manager does not support this operation");
            Ok(atom)
        };
        let (kind, data) = match *op {
            WindowOp::Activate => (atom(b"_NET_ACTIVE_WINDOW")?, [2, 0, 0, 0, 0]),
            WindowOp::Close => (atom(b"_NET_CLOSE_WINDOW")?, [0, 2, 0, 0, 0]),
            WindowOp::Minimize => (atom(b"WM_CHANGE_STATE")?, [3, 0, 0, 0, 0]),
            WindowOp::Restore if self.minimized()?.contains(guard) => {
                (atom(b"_NET_ACTIVE_WINDOW")?, [2, 0, 0, 0, 0])
            }
            WindowOp::Maximize | WindowOp::Restore => (
                atom(b"_NET_WM_STATE")?,
                [
                    u32::from(matches!(op, WindowOp::Maximize)),
                    atom(b"_NET_WM_STATE_MAXIMIZED_HORZ")?,
                    atom(b"_NET_WM_STATE_MAXIMIZED_VERT")?,
                    2,
                    0,
                ],
            ),
            WindowOp::Move { x, y } => (
                atom(b"_NET_MOVERESIZE_WINDOW")?,
                [0x230a, x as u32, y as u32, 0, 0],
            ),
            WindowOp::Resize { width, height } => (
                atom(b"_NET_MOVERESIZE_WINDOW")?,
                [0x2c00, 0, 0, width.into(), height.into()],
            ),
        };
        if matches!(op, WindowOp::Move { .. } | WindowOp::Resize { .. }) {
            let monitors = self
                .monitors()?
                .iter()
                .map(|m| Rect {
                    x: m.x,
                    y: m.y,
                    width: m.width,
                    height: m.height,
                })
                .collect::<Vec<_>>();
            op.validate(&monitors)?;
        }
        let clients = self.property(
            self.root,
            atom(b"_NET_CLIENT_LIST")?,
            AtomEnum::WINDOW,
            65536,
        )?;
        ensure!(
            clients.contains(&id)
                && (self.window(id).as_ref().ok() == Some(guard)
                    || matches!(op, WindowOp::Activate | WindowOp::Restore)
                        && self.minimized()?.contains(guard)),
            "Managed window changed. Observe again."
        );
        let event = x::ClientMessageEvent::new(32, id, kind, data);
        self.live()?;
        x::send_event(
            &self.conn,
            false,
            self.root,
            x::EventMask::SUBSTRUCTURE_REDIRECT | x::EventMask::SUBSTRUCTURE_NOTIFY,
            event,
        )?
        .check()?;
        Ok(json!({"sent":true}))
    }
    pub(super) fn minimized(&self) -> Result<Vec<Window>> {
        let state = self.atom(b"WM_STATE")?;
        if state == 0 {
            return Ok(vec![]);
        }
        let mut result = Vec::new();
        for id in self.property(
            self.root,
            self.atom(b"_NET_CLIENT_LIST")?,
            AtomEnum::WINDOW,
            150,
        )? {
            let Ok(p) = x::get_property(&self.conn, false, id, state, state, 0, 2)?.reply() else {
                continue;
            };
            if p.value32().and_then(|mut v| v.next()) == Some(3)
                && let Ok(w) = self.window_details(id)
            {
                result.push(w);
            }
        }
        Ok(result)
    }
}
