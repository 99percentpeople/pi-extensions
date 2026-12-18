//! Pure macOS point-grid and input policy (also tested on non-Apple hosts).
use crate::protocol::Rect;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tile {
    pub display: u32,
    pub source: (i32, i32),
    pub destination: (i32, i32),
    pub width: u16,
    pub height: u16,
}
pub fn tile(display: u32, screen: Rect, area: Rect) -> Option<Tile> {
    let edges = |r: Rect| {
        let (x, y) = (i32::from(r.x), i32::from(r.y));
        (x, y, x + i32::from(r.width), y + i32::from(r.height))
    };
    let (sx, sy, sr, sb) = edges(screen);
    let (ax, ay, ar, ab) = edges(area);
    let (x, y, right, bottom) = (sx.max(ax), sy.max(ay), sr.min(ar), sb.min(ab));
    // SCStreamConfiguration is top-left relative to its display, while the
    // Quartz bitmap context is bottom-left relative to the output crop.
    (x < right && y < bottom).then(|| Tile {
        display,
        source: (x - sx, y - sy),
        destination: (x - ax, ab - bottom),
        width: (right - x) as u16,
        height: (bottom - y) as u16,
    })
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layers {
    pub pid: i32,
    pub windows: Vec<u32>,
}
impl Layers {
    pub fn validate(&self, displays: usize) -> Result<()> {
        ensure!(
            self.pid > 0
                && self.windows.len() == displays + 1
                && !self.windows.contains(&0)
                && self.windows.iter().collect::<HashSet<_>>().len() == self.windows.len(),
            "Cannot identify the control indicator windows"
        );
        Ok(())
    }
}

#[derive(Serialize)]
pub struct Element {
    pub role: String,
    pub password: bool,
    #[serde(skip)]
    pub identifier: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bounds: Option<Rect>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
}
impl Element {
    // AX explicitly distinguishes an unset subrole (NoValue) from failure to
    // query it. The latter must not authorize reading labels or sending text.
    pub fn read(mut string: impl FnMut(&str) -> Result<Option<String>>) -> Self {
        let role = string("AXRole").ok().flatten().unwrap_or_default();
        let sensitive = |value: &str| matches!(value, "" | "AXUnknown" | "AXSecureTextField");
        let password = sensitive(&role)
            || match string("AXSubrole") {
                Ok(subrole) => subrole.as_deref().is_some_and(sensitive),
                Err(_) => true,
            };
        let mut info = Self {
            role,
            password,
            identifier: String::new(),
            name: None,
            bounds: None,
            enabled: None,
        };
        if !password {
            info.identifier = string("AXIdentifier")
                .ok()
                .flatten()
                .unwrap_or_default()
                .chars()
                .take(96)
                .collect();
            info.name = string("AXTitle")
                .ok()
                .flatten()
                .map(|v| v.chars().take(160).collect());
        }
        info
    }
    pub fn can_type(&self) -> bool {
        !self.password && self.enabled != Some(false)
    }
}

pub fn validate_chord(code: u16, modifiers: &[String]) -> Result<()> {
    // Only the key positions emitted by keyboard.ts, never raw modifier keys.
    ensure!(
        matches!(code,0..=9 | 11..=38 | 40 | 43..=49 | 51 | 53 | 96..=101 | 103 | 109 | 111 | 115..=126)
            && modifiers.len() <= 4
            && modifiers.iter().enumerate().all(|(i, m)| matches!(
                m.as_str(),
                "ctrl" | "shift" | "alt" | "meta"
            ) && !modifiers[..i].contains(m)),
        "Invalid macOS chord"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clip_displays_in_global_points_and_flip_only_the_destination() {
        let area = Rect {
            x: -20,
            y: -10,
            width: 60,
            height: 70,
        };
        let left = Rect {
            x: -800,
            y: -400,
            width: 800,
            height: 440,
        };
        let main = Rect {
            x: 0,
            y: 0,
            width: 1280,
            height: 960,
        };
        assert_eq!(
            tile(7, left, area),
            Some(Tile {
                display: 7,
                source: (780, 390),
                destination: (0, 20),
                width: 20,
                height: 50
            })
        );
        assert_eq!(
            tile(2, main, area),
            Some(Tile {
                display: 2,
                source: (0, 0),
                destination: (20, 0),
                width: 40,
                height: 60
            })
        );
        assert_eq!(tile(2, main, left), None);
    }
    #[test]
    fn protected_or_unknown_ax_fields_never_query_identity_or_labels() {
        for (role, subrole) in [
            ("AXUnknown", None),
            ("AXSecureTextField", None),
            ("AXTextField", Some("AXSecureTextField")),
            ("AXTextField", None),
        ] {
            let info = Element::read(|key| match key {
                "AXRole" => Ok(Some(role.to_owned())),
                "AXSubrole" => subrole
                    .map(|s| Some(s.to_owned()))
                    .ok_or_else(|| anyhow::anyhow!("AX error")),
                _ => panic!("unsafe AX query: {key}"),
            });
            assert!(info.password && !info.can_type());
            assert!(info.identifier.is_empty() && info.name.is_none());
        }
        let mut info = Element::read(|key| {
            Ok(match key {
                "AXRole" => Some("AXTextArea".into()),
                "AXSubrole" => None,
                "AXIdentifier" => Some("fixture-id".into()),
                "AXTitle" => Some("Fixture".into()),
                _ => panic!("unexpected AX query: {key}"),
            })
        });
        assert!(info.can_type());
        info.enabled = Some(false);
        assert!(!info.can_type());
        assert!(!serde_json::to_string(&info).unwrap().contains("fixture-id"));
    }
    #[test]
    fn require_distinct_live_layer_ids_and_only_planned_keys() {
        let hud = Layers {
            pid: 42,
            windows: vec![7, 8, 9],
        };
        hud.validate(2).unwrap();
        assert!(hud.validate(3).is_err());
        for windows in [vec![0, 8, 9], vec![7, 8, 8], vec![]] {
            assert!(Layers { pid: 42, windows }.validate(2).is_err());
        }
        validate_chord(0, &["meta".into(), "shift".into()]).unwrap();
        validate_chord(118, &[]).unwrap(); // F4
        assert!(validate_chord(55, &[]).is_err());
        assert!(validate_chord(0, &["meta".into(), "meta".into()]).is_err());
    }
}
