//! Post-input focus is an observation, not proof that the application accepted
//! input. Never attach a previous receiver or return a control's name or value.
use crate::protocol::{Action, Step, WindowOp};
use anyhow::Result;
use serde::Serialize;
use serde_json::Value;
use std::time::{Duration, Instant};

#[derive(PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Hint {
    pub focus_id: String,
    pub window: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
}

// A click/key can return before the receiving thread has consumed it. Only
// repeat reads; a missing sample breaks stability. Lease errors are fatal.
pub fn settle<T>(
    mut live: impl FnMut() -> Result<()>,
    mut sample: impl FnMut() -> Option<T>,
    same: impl Fn(&T, &T) -> bool,
) -> Result<Option<T>> {
    let until = Instant::now() + Duration::from_millis(300);
    let mut last = None;
    for delay in [40, 30, 30, 30, 30, 30, 30, 30] {
        live()?;
        std::thread::sleep(Duration::from_millis(delay));
        live()?;
        let now = sample();
        live()?;
        if let (Some(a), Some(b)) = (&last, &now)
            && same(a, b)
        {
            return Ok(now);
        }
        if Instant::now() >= until {
            break;
        }
        last = now;
    }
    Ok(None)
}

pub fn after(
    action: &Action,
    result: &mut Value,
    observe: impl FnOnce() -> Result<Option<Hint>>,
) -> Result<()> {
    if matches!(
        action,
        Action::Input(Step::Click(_) | Step::Key { .. })
            | Action::Sequence { .. }
            | Action::Window {
                op: WindowOp::Activate
            }
            | Action::Browser(_)
            | Action::Uia { .. }
    ) {
        let hint = observe()?;
        result["focusAfter"] = serde_json::to_value(hint.filter(|h| {
            !h.focus_id.is_empty()
                && h.focus_id.encode_utf16().count() <= 512
                && !h.focus_id.chars().any(char::is_control)
        }))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::bail;

    #[test]
    fn stale_and_interrupted_observations_never_become_the_next_pin() {
        let mut samples = [Some("old"), None, Some("old"), Some("new"), Some("new")].into_iter();
        let result = settle(|| Ok(()), || samples.next().unwrap(), PartialEq::eq).unwrap();
        assert_eq!(result, Some("new"));
        assert_eq!(samples.len(), 0);
        let mut unstable = (0..).map(Some);
        assert_eq!(
            settle(|| Ok(()), || unstable.next().unwrap(), PartialEq::eq).unwrap(),
            None
        );
        assert!(settle::<u8>(|| bail!("revoked"), || panic!(), PartialEq::eq).is_err());
    }
}
