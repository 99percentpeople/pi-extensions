//! The host plans expressions, chords and drags. Only resolved desktop commands
//! cross this pipe. stdout is reserved for PI1 frames (or one raw reply).
use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, Read, Write};

const MAX_LINE: u64 = 8 * 1024 * 1024;
pub const MAX_REPLY: usize = 32 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
pub struct Rect {
    pub x: i16,
    pub y: i16,
    pub width: u16,
    pub height: u16,
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
pub struct Window {
    pub id: String,
    pub title: String,
    #[cfg(windows)]
    #[serde(default)]
    pub pid: u32,
    #[cfg(windows)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    #[serde(flatten)]
    pub bounds: Rect,
}

// Only for a subsequent step in the same guarded input sequence. Do not
// weaken equality for preflight, activation, captures, browser or UIA actions.
#[cfg(any(windows, test))]
impl Window {
    pub fn edit_marker_changed(&self, other: &Self) -> bool {
        let prefix = |s: &str, base: &str| {
            !base.is_empty() && ["* ", "● "].iter().any(|p| s.strip_prefix(p) == Some(base))
        };
        (prefix(&self.title, &other.title) || prefix(&other.title, &self.title))
            && self.same_frame(other)
    }

    pub fn same_frame(&self, other: &Self) -> bool {
        #[cfg(windows)]
        if self.pid == 0 || self.owner.is_some() {
            return false;
        }
        let mut expected = self.clone();
        expected.title.clone_from(&other.title);
        expected == *other
    }
}

// Keep browser-only reads separate from platform input, session and HUD
// commands. Both modes use the same PI1 pipe and response size checks.
#[derive(Deserialize)]
#[serde(untagged)]
pub enum Command {
    Desktop(Box<Request>),
    Browser(crate::browser::Query),
}

#[derive(Deserialize)]
pub struct Request {
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    #[serde(default)]
    pub remote: bool,
    #[cfg(windows)]
    #[serde(rename = "windowsSessionId")]
    pub session: Option<u32>,
    #[cfg(windows)]
    #[serde(default, rename = "keyboardOnly")]
    pub keyboard_only: bool,
    #[cfg(windows)]
    #[serde(rename = "eventWait")]
    pub event_wait: Option<crate::platform::EventWait>,
    #[cfg(windows)]
    #[serde(rename = "afterRegion")]
    pub after: Option<AfterRegion>,
    pub lease: Option<String>,
    pub guard: Option<Window>,
    pub control: Option<crate::controls::Selector>,
    #[serde(default)]
    pub monitors: Vec<Rect>,
    #[serde(flatten)]
    pub action: Action,
}

#[cfg(windows)]
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AfterRegion {
    #[serde(flatten)]
    pub area: Rect,
    pub monitors: Vec<Rect>,
    pub settle_ms: u16,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase")]
pub enum Action {
    Status,
    Windows,
    Focus,
    #[serde(rename = "prepareKeyboard", rename_all = "camelCase")]
    PrepareKeyboard {
        #[serde(default)]
        auto_activate: bool,
    },
    Screenshot(Rect),
    Browser(crate::browser::Input),
    Window {
        #[serde(flatten)]
        op: WindowOp,
    },
    Clipboard {
        #[serde(flatten)]
        op: ClipboardOp,
    },
    #[serde(rename_all = "camelCase")]
    Insert {
        text: String,
        focus_id: String,
        #[serde(default)]
        verify_text: bool,
    },
    Inspect,
    Uia {
        element: String,
        operation: crate::controls::Operation,
    },
    #[cfg(windows)]
    #[serde(rename = "waitUntil")]
    WaitUntil,
    #[serde(rename_all = "camelCase")]
    Sequence {
        steps: Vec<Step>,
        #[serde(default)]
        auto_activate: bool,
        step_guards: Option<Vec<Option<Window>>>,
    },
    #[serde(untagged)]
    Input(Step),
}

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "lowercase")]
pub enum WindowOp {
    Activate,
    Minimize,
    Maximize,
    Restore,
    Close,
    Move { x: i16, y: i16 },
    Resize { width: u16, height: u16 },
}

impl WindowOp {
    pub fn validate(&self, monitors: &[Rect]) -> anyhow::Result<()> {
        match *self {
            Self::Move { x, y } => ensure!(
                crate::plan::contains(monitors, x, y),
                "Window origin is outside all monitors"
            ),
            Self::Resize { width, height } => ensure!(
                (1..=32767).contains(&width) && (1..=32767).contains(&height),
                "Invalid window size"
            ),
            _ => (),
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(
    tag = "operation",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub enum ClipboardOp {
    Status,
    Clear,
    Copy {
        focus_id: String,
    },
    #[serde(rename = "pasteCurrent")]
    PasteCurrent {
        focus_id: String,
    },
    Read,
    Write {
        text: String,
    },
    Paste {
        text: String,
        focus_id: String,
    },
}

pub fn check_text(text: &str, clipboard: bool) -> Result<()> {
    ensure!(
        !text.is_empty()
            && text.encode_utf16().count() <= 16384
            && !text.contains('\0')
            && (clipboard || !text.chars().any(|c| c.is_control() && c != '\n')),
        "Invalid or oversized text"
    );
    Ok(())
}

#[derive(Deserialize)]
#[serde(
    tag = "action",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub enum Step {
    Wait {
        ms: u16,
    },
    Key {
        chord: Chord,
        focus_id: Option<String>,
        #[cfg(windows)]
        pin_title: Option<crate::receiver::TitleChange>,
    },
    Paste {
        text: String,
        focus_id: Option<String>,
        #[cfg(windows)]
        pin_title: Option<crate::receiver::TitleChange>,
    },
    Type {
        text: String,
        type_delay_ms: Option<u16>,
        focus_id: Option<String>,
        #[cfg(windows)]
        pin_title: Option<crate::receiver::TitleChange>,
    },
    Move(Pointer),
    Click(Pointer),
    Scroll(Pointer),
    Mousedown(Pointer),
    Mouseup {
        button: Button,
    },
}

#[derive(Deserialize)]
pub struct Chord {
    #[cfg(target_os = "linux")]
    pub x11: String,
    #[cfg(target_os = "macos")]
    pub mac: MacChord,
    #[cfg(windows)]
    pub windows: Vec<u16>,
    #[cfg(windows)]
    #[serde(default, rename = "preferScanCodes")]
    pub prefer_scan_codes: bool,
}

#[cfg(target_os = "macos")]
#[derive(Deserialize)]
pub struct MacChord {
    pub code: u16,
    pub modifiers: Vec<String>,
}

#[derive(Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Button {
    Left,
    Middle,
    Right,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pointer {
    pub x: Option<i16>,
    pub y: Option<i16>,
    pub button: Button,
    pub count: u8,
    pub delta: Option<i8>,
    pub hold_ms: Option<u16>,
    pub motion: Option<Motion>,
    #[serde(default)]
    pub modifiers: Vec<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Trajectory {
    #[default]
    Straight,
    Curve,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Motion {
    #[serde(default)]
    pub trajectory: Trajectory,
    pub samples: Vec<(u32, f64)>,
    pub end_us: u32,
    pub min_distance: u8,
}

fn frame(out: &mut impl Write, data: &[u8]) -> Result<()> {
    writeln!(out, "PI1 {}", data.len())?;
    out.write_all(data)?;
    out.flush()?;
    Ok(())
}

pub fn read_message<T: serde::de::DeserializeOwned>(input: &mut impl BufRead) -> Result<Option<T>> {
    let mut line = Vec::new();
    let size = input
        .by_ref()
        .take(MAX_LINE + 1)
        .read_until(b'\n', &mut line)?;
    if size == 0 {
        return Ok(None);
    }
    ensure!(
        size as u64 <= MAX_LINE && line.pop() == Some(b'\n'),
        "Invalid or incomplete desktop request"
    );
    if line.last() == Some(&b'\r') {
        line.pop();
    }
    // Never include a malformed request or typed text in diagnostics.
    let message = STANDARD
        .decode(&line)
        .ok()
        .and_then(|data| serde_json::from_slice(&data).ok())
        .ok_or_else(|| anyhow::anyhow!("Invalid desktop request"))?;
    Ok(Some(message))
}

pub fn run(
    mut input: impl BufRead,
    mut out: impl Write,
    serve: bool,
    mut dispatch: impl FnMut(Command) -> Result<Vec<u8>>,
) -> Result<()> {
    if serve {
        frame(&mut out, if cfg!(windows) { b"region-v1" } else { b"" })?;
    }
    loop {
        let Some(request) = read_message(&mut input)? else {
            ensure!(serve, "Missing desktop request");
            return Ok(());
        };
        let result = dispatch(request).and_then(|data| {
            ensure!(
                data.len() <= MAX_REPLY,
                "Desktop result exceeds 32 MiB. Use a smaller region."
            );
            Ok(data)
        });
        if !serve {
            out.write_all(&result?)?;
            out.flush()?;
            return Ok(());
        }
        match result {
            Ok(data) => frame(&mut out, &data)?,
            Err(error) => frame(&mut out, format!("!{error}").as_bytes())?,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_exact_dirty_marker_transitions_preserve_identity() {
        let base: Window = serde_json::from_value(serde_json::json!({"id":"42","pid":23,"title":"Demo","x":1,"y":2,"width":640,"height":480})).unwrap();
        for prefix in ["* ", "● "] {
            let mut edited = base.clone();
            edited.title = format!("{prefix}Demo");
            assert!(base.edit_marker_changed(&edited) && edited.edit_marker_changed(&base));
            assert!(edited != base);
            edited.bounds.x += 2;
            assert!(!base.edit_marker_changed(&edited));
            edited.bounds = base.bounds;
            edited.id = "43".into();
            assert!(!base.edit_marker_changed(&edited));
        }
        let mut other = base.clone();
        other.title = "● Other".into();
        assert!(!base.edit_marker_changed(&other));
    }
    #[test]
    fn browser_input_is_always_desktop_bound_and_rejects_arbitrary_commands() {
        let mut message = serde_json::json!({"action":"browser","operation":"click","tab":"abc","port":9222,"element":"dom:0123456789abcdef01234567","remote":true,"lease":"lease","guard":{"id":"123","title":"Test","x":0,"y":0,"width":600,"height":400}});
        assert!(
            matches!(serde_json::from_value::<Command>(message.clone()).unwrap(),Command::Desktop(req) if req.lease.as_deref()==Some("lease") && req.guard.is_some() && matches!(req.action,Action::Browser(_)))
        );
        for key in ["expression", "url", "method", "selector", "script"] {
            message[key] = "not supported".into();
            assert!(serde_json::from_value::<Command>(message.clone()).is_err());
            message.as_object_mut().unwrap().remove(key);
        }
        assert!(check_text(&"😀".repeat(8192), false).is_ok());
        for text in ["", "x\0", "x\r", &"😀".repeat(8193)] {
            assert!(check_text(text, false).is_err())
        }
    }
    #[test]
    fn raw_and_framed_replies_preserve_binary_bytes() {
        let line = format!("{}\n", STANDARD.encode(r#"{"action":"status"}"#));
        let mut out = vec![];
        run(line.as_bytes(), &mut out, false, |_| Ok(vec![0, 10, 255])).unwrap();
        assert_eq!(out, [0, 10, 255]);
        out.clear();
        let mut count = 0;
        run(line.repeat(2).as_bytes(), &mut out, true, |_| {
            count += 1;
            if count == 1 {
                anyhow::bail!("guard")
            }
            Ok(vec![0, 10, 255])
        })
        .unwrap();
        let hello = if cfg!(windows) {
            &b"PI1 9\nregion-v1"[..]
        } else {
            &b"PI1 0\n"[..]
        };
        assert_eq!(
            out.strip_prefix(hello),
            Some(&b"PI1 6\n!guardPI1 3\n\0\n\xff"[..])
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_wire_preserves_session_wait_plan_and_crop() {
        let mut value = serde_json::json!({
            "action":"waitUntil", "windowsSessionId":7, "remote":true,
            "eventWait":{"condition":"windowGone","title":"Fixture","timeoutMs":500,"intervalMs":1000}
        });
        let req: Request = serde_json::from_value(value.clone()).unwrap();
        assert!(matches!(req.action, Action::WaitUntil));
        assert_eq!(req.session, Some(7));
        assert!(req.event_wait.is_some());
        value["action"] = "sequence".into();
        value["steps"] =
            serde_json::json!([{"action":"key","chord":{"windows":[17,65]},"focusId":"win:1:2"}]);
        value["afterRegion"] =
            serde_json::json!({"x":-5,"y":10,"width":10,"height":10,"settleMs":25,"monitors":[]});
        let req: Request = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(req.after.unwrap().area.x, -5);
        let Action::Sequence { steps, .. } = req.action else {
            panic!()
        };
        assert!(
            matches!(&steps[0],Step::Key{chord,focus_id,..} if chord.windows==[17,65] && focus_id.as_deref()==Some("win:1:2"))
        );
        value["eventWait"] = serde_json::json!({"condition":"controlState","window":"42",
            "control":{"automationId":"box","toggle":"Off"},"timeoutMs":500,"intervalMs":1000});
        let req: Request = serde_json::from_value(value.clone()).unwrap();
        assert!(req.event_wait.is_some());
        value["action"] = "uia".into();
        value["element"] = "uia:0123456789abcdef01234567".into();
        value["operation"] = "toggle".into();
        let req: Request = serde_json::from_value(value.clone()).unwrap();
        assert!(matches!(
            req.action,
            Action::Uia {
                operation: crate::controls::Operation::Toggle,
                ..
            }
        ));
        value["operation"] = "setValue".into();
        assert!(serde_json::from_value::<Request>(value).is_err());
    }

    #[test]
    fn reject_truncated_unknown_and_oversized_requests_before_dispatch() {
        for line in [
            STANDARD.encode(r#"{"action":"status"}"#),
            format!("{}\n", STANDARD.encode(r#"{"action":"bad"}"#)),
            "A".repeat(MAX_LINE as usize + 1),
        ] {
            assert!(run(line.as_bytes(), Vec::new(), true, |_| panic!("dispatched")).is_err());
        }
    }
}
