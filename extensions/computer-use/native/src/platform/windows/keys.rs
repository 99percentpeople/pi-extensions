//! Windows keyboard packets. This module builds SDK records but never calls
//! user32, so tests can inspect the actual SendInput batches on any host.
use anyhow::{Result, bail, ensure};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;

// An IME's reported mode is a hint, never proof of ASCII output.
pub fn ime_mode(open: Option<usize>, conversion: impl FnOnce() -> Option<usize>) -> &'static str {
    const NATIVE_OR_FULL_WIDTH: usize = 0x01 | 0x08;
    match open {
        Some(0) => "closed",
        Some(1) => match conversion() {
            Some(flags) if flags <= 0xffff && flags & NATIVE_OR_FULL_WIDTH != 0 => "native",
            Some(flags) if flags <= 0xffff => "alphanumeric",
            _ => "unknown",
        },
        _ => "unknown",
    }
}

// dwExtraInfo is visible to other applications. Never put the lease in it.
pub fn escape_tag(lease: &str) -> usize {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(lease.as_bytes());
    usize::from_le_bytes(hash[..size_of::<usize>()].try_into().unwrap()) | 1
}

#[derive(Default, Clone, Copy)]
pub struct EscapeState {
    stopped: bool,
    poll_after: Option<std::time::Instant>,
}

impl EscapeState {
    // Latch even a very short physical press, including during a synthetic
    // pair. A missing key-up must never indefinitely mask the polling backup.
    pub fn observe(
        &mut self,
        tag: usize,
        extra: usize,
        injected: bool,
        up: bool,
        now: std::time::Instant,
    ) {
        if injected && tag != 0 && extra == tag {
            // The hook runs *before* the async state changes. Even on key-up
            // the next poll can briefly see our own key still down.
            self.poll_after = Some(now + std::time::Duration::from_millis(if up { 8 } else { 50 }));
        } else if !up {
            self.stopped = true;
        }
    }
    pub fn stop(self, down: bool, now: std::time::Instant) -> bool {
        self.stopped || (down && self.poll_after.is_none_or(|until| now >= until))
    }
}

pub fn key(vk: u16, scan: u16, up: bool) -> INPUT {
    tagged_key(vk, scan, up, 0)
}

fn tagged_key(vk: u16, scan: u16, up: bool, tag: usize) -> INPUT {
    let flags = match vk {
        0 => KEYEVENTF_UNICODE,
        33..=40 | 46 | VK_LWIN => KEYEVENTF_EXTENDEDKEY,
        _ => 0,
    } | if up { KEYEVENTF_KEYUP } else { 0 };
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                dwExtraInfo: if vk == VK_ESCAPE { tag } else { 0 },
                ..Default::default()
            },
        },
    }
}

pub enum Keys<'a> {
    Chord(&'a [u16]),
    Text(&'a str),
}

// Only explicit modified letters on a confirmed Blender surface use physical
// scan codes. Keep text, navigation, clipboard shortcuts and other apps on
// their original path. Never mix representations within a single shortcut.
pub fn scan_candidate(keys: &[u16]) -> bool {
    keys.split_last().is_some_and(|(&letter, mods)| {
        (VK_A..=VK_Z).contains(&letter)
            && mods.contains(&VK_SHIFT)
            && mods
                .iter()
                .all(|k| matches!(*k, VK_CONTROL | VK_SHIFT | VK_MENU))
    })
}

pub fn mapped_scans(keys: &[u16], mut map: impl FnMut(u16) -> Option<u16>) -> Option<Vec<u16>> {
    if !scan_candidate(keys) {
        return None;
    }
    keys.iter()
        .map(|&vk| map(vk).filter(|s| (1..=0x7f).contains(s)))
        .collect()
}

fn scan_event(scan: u16, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wScan: scan,
                dwFlags: KEYEVENTF_SCANCODE | if up { KEYEVENTF_KEYUP } else { 0 },
                ..Default::default()
            },
        },
    }
}

impl Keys<'_> {
    pub fn send(self, dispatch: impl FnMut(&[INPUT]) -> usize) -> Result<()> {
        self.send_with_options(None, 0, dispatch)
    }

    pub fn send_with_options(
        self,
        scans: Option<&[u16]>,
        escape_tag: usize,
        mut dispatch: impl FnMut(&[INPUT]) -> usize,
    ) -> Result<()> {
        let mut events = Vec::new();
        match self {
            Self::Text(text) => {
                for unit in text.encode_utf16() {
                    events.extend([key(0, unit, false), key(0, unit, true)]);
                }
            }
            Self::Chord(keys) => {
                if let Some(codes) = scans {
                    ensure!(codes.len() == keys.len(), "Incomplete shortcut mapping");
                    events.extend(codes.iter().map(|&s| scan_event(s, false)));
                    events.extend(codes.iter().rev().map(|&s| scan_event(s, true)));
                } else {
                    events.extend(keys.iter().map(|&k| tagged_key(k, 0, false, escape_tag)));
                    events.extend(
                        keys.iter()
                            .rev()
                            .map(|&k| tagged_key(k, 0, true, escape_tag)),
                    );
                }
            }
        }
        let n = dispatch(&events);
        if n == events.len() {
            return Ok(());
        }
        // Release only the pressed prefix. Never replay missing input or
        // send the low surrogate if the high surrogate was interrupted.
        let releases = match self {
            Self::Text(_) => &events[n..n + n % 2],
            Self::Chord(_) => {
                let held = n.min(events.len() - n);
                &events[events.len() - held..]
            }
        };
        if !releases.is_empty() {
            ensure!(
                dispatch(releases) == releases.len(),
                "Cannot confirm Windows key release"
            );
        }
        bail!("Keyboard input incomplete. Observe before retrying.")
    }
}

/// One native dispatch and its following pause. LF is a real Enter key.
pub fn typing(mut text: &str, delay: u16) -> impl Iterator<Item = (Keys<'_>, u16)> {
    // SendInput reports queue insertion, not consumption by the editor/IME.
    // Don't flood it with a line of VK_PACKETs. Pace the whole mixed request
    // (even the ASCII runs), keeping both halves of a surrogate pair together.
    // This fits the host's existing 10 ms per-character scheduling allowance.
    const UNICODE_GAP_MS: u16 = 8;
    let minimum = if text.is_ascii() { 0 } else { UNICODE_GAP_MS };
    std::iter::from_fn(move || {
        let first = text.chars().next()?;
        let enter = first == '\n';
        let n = if enter || delay > 0 || minimum > 0 {
            first.len_utf8()
        } else {
            text.find('\n').unwrap_or(text.len())
        };
        let (part, rest) = text.split_at(n);
        text = rest;
        let keys = if enter {
            Keys::Chord(&[VK_RETURN])
        } else {
            Keys::Text(part)
        };
        // Keep the safety gap at a step boundary too: a sequence may go
        // straight from a trailing Enter to typing the next line.
        let requested = if rest.is_empty() { 0 } else { delay };
        let pause = requested.max(if enter { 50 } else { minimum });
        Some((keys, pause))
    })
}

/// Excel can replace the focused grid receiver after the first dispatch.
/// Reject the entire multi-packet edit before yielding even the first packet.
pub fn guarded_typing(
    text: &str,
    delay: u16,
    excel_cell: impl FnOnce() -> bool,
) -> Result<impl Iterator<Item = (Keys<'_>, u16)>> {
    if typing(text, delay).nth(1).is_some() && excel_cell() {
        bail!(
            "Excel cell would switch to an editor mid-input. No text sent. Use F2, check the editor and selection, then type; F2 edits existing contents."
        );
    }
    Ok(typing(text, delay))
}

/// A canvas that opens a command editor in response to typing may transfer
/// *the unsent suffix* once. Never retry a dispatch, even on a focus error.
pub enum Receiver<T> {
    Same,
    Pending,
    Editor(T),
}

pub fn send_command<T>(
    mut target: T,
    text: &str,
    delay: u16,
    mut observe: impl FnMut(&T) -> Result<Receiver<T>>,
    mut send: impl FnMut(&T, Keys<'_>) -> Result<()>,
    mut wait: impl FnMut(u16) -> Result<()>,
) -> Result<Option<T>> {
    let mut transferred = false;
    // Never queue the entire ASCII line while the drawing still has focus.
    for (i, (keys, pause)) in typing(text, delay.max(8)).enumerate() {
        if i > 0 {
            let mut ready = false;
            for _ in 0..=12 {
                match observe(&target)? {
                    Receiver::Same => {
                        ready = true;
                        break;
                    }
                    Receiver::Pending => (),
                    Receiver::Editor(next) if !transferred => {
                        target = next;
                        transferred = true;
                        // Require another identical, live observation before sending.
                    }
                    Receiver::Editor(_) => {
                        bail!("Command editor changed. Observe before retrying.")
                    }
                }
                wait(15)?;
            }
            ensure!(
                ready,
                "Command focus did not settle. Observe before retrying."
            );
        }
        send(&target, keys)?;
        wait(if i == 0 { pause.max(45) } else { pause })?;
    }
    Ok(transferred.then_some(target))
}

#[cfg(test)]
#[allow(unsafe_code)] // Inspect only the initialized KEYBDINPUT arm.
mod tests {
    use super::*;

    fn record(event: &INPUT) -> KEYBDINPUT {
        assert_eq!(event.r#type, INPUT_KEYBOARD);
        unsafe { event.Anonymous.ki }
    }

    #[test]
    fn ime_hint_never_guesses_a_failed_query_or_queries_a_closed_ime() {
        assert_eq!(ime_mode(None, || unreachable!()), "unknown");
        assert_eq!(ime_mode(Some(0), || unreachable!()), "closed");
        assert_eq!(ime_mode(Some(1), || None), "unknown");
        assert_eq!(ime_mode(Some(1), || Some(usize::MAX)), "unknown");
        assert_eq!(ime_mode(Some(1), || Some(0)), "alphanumeric");
        assert_eq!(ime_mode(Some(1), || Some(0x401)), "native");
        assert_eq!(ime_mode(Some(1), || Some(8)), "native");
    }

    #[test]
    fn escape_tag_is_scoped_to_the_lease_and_only_escape_packets() {
        let tag = escape_tag("first");
        assert_ne!(tag, 0);
        assert_ne!(tag, escape_tag("second"));
        let mut batches = vec![];
        let result = Keys::Chord(&[VK_SHIFT, VK_ESCAPE]).send_with_options(None, tag, |events| {
            batches.push(
                events
                    .iter()
                    .map(|e| record(e).dwExtraInfo)
                    .collect::<Vec<_>>(),
            );
            2 // Interrupt the chord after both key-downs, then release both.
        });
        assert!(result.is_err());
        assert_eq!(batches, [vec![0, tag, tag, 0], vec![tag, 0]]);
    }

    #[test]
    fn only_own_injected_escape_is_exempt_and_polling_recovers_after_a_lost_release() {
        use std::time::{Duration, Instant};
        let now = Instant::now();
        let mut state = EscapeState::default();
        assert!(state.stop(true, now));
        state.observe(42, 42, true, false, now);
        assert!(!state.stop(true, now));
        assert!(state.stop(true, now + Duration::from_millis(51)));
        for (extra, injected) in [(42, false), (0, false), (0, true), (43, true)] {
            let mut interrupted = state;
            interrupted.observe(42, extra, injected, false, now);
            interrupted.observe(42, 42, true, true, now);
            assert!(interrupted.stop(false, now));
        }
        state.observe(42, 42, true, true, now);
        assert!(!state.stop(true, now)); // Async key state can lag the up event.
        assert!(!state.stop(false, now + Duration::from_millis(10)));
        assert!(state.stop(true, now + Duration::from_millis(10)));
    }

    fn check(text: &str, delay: u16) {
        let mut units = Vec::new();
        let mut batches = typing(text, delay).peekable();
        while let Some((keys, pause)) = batches.next() {
            let mut part = vec![];
            keys.send(|events| {
                let (pairs, remainder) = events.as_chunks::<2>();
                assert!(remainder.is_empty());
                for pair in pairs {
                    let (down, up) = (record(&pair[0]), record(&pair[1]));
                    assert_eq!((down.wVk, down.wScan), (up.wVk, up.wScan));
                    assert_eq!(up.dwFlags, down.dwFlags | KEYEVENTF_KEYUP);
                    if down.wVk == VK_RETURN {
                        assert_eq!((down.wScan, down.dwFlags), (0, 0));
                        part.push(10);
                    } else {
                        assert_eq!((down.wVk, down.dwFlags), (0, KEYEVENTF_UNICODE));
                        part.push(down.wScan);
                    }
                }
                events.len()
            })
            .unwrap();
            let scalar = String::from_utf16(&part).unwrap();
            assert_eq!(scalar.chars().count(), 1, "one scalar per dispatch");
            let requested = if batches.peek().is_some() { delay } else { 0 };
            let minimum = if scalar == "\n" {
                50
            } else if text.is_ascii() {
                0
            } else {
                8
            };
            assert_eq!(pause, requested.max(minimum));
            units.extend(part);
        }
        assert_eq!(units, text.encode_utf16().collect::<Vec<_>>());
    }

    #[test]
    fn reject_multi_packet_excel_cell_edits_before_yielding_any_input() {
        for (text, delay) in [("品名", 0), ("AB", 10), ("A\n", 0)] {
            let err = guarded_typing(text, delay, || true).err().unwrap();
            assert!(err.to_string().contains("No text sent. Use F2"));
            assert_eq!(guarded_typing(text, delay, || false).unwrap().count(), 2);
        }
        assert_eq!(guarded_typing("品", 0, || true).unwrap().count(), 1);
    }

    #[test]
    fn mixed_text_keeps_distinct_unicode_packets_and_line_breaks() {
        let sample = format!("长文本输入测试 ABC abc {}", "中文，English１２。".repeat(5));
        assert_eq!(sample.chars().count(), 81);
        check(&sample, 0);
        check("中文😀 A\n\nＢ，e\u{301}。\n", 0);
        check("中A。", 1);
        check("ASCII\n😀", 25);
        check("a\nb", 100);
        check("abc\n", 1);
        let line = format!("{}{}", "中文，English１２。".repeat(5), "x".repeat(71));
        let mut text = vec![line; 12].join("\n");
        text.pop(); // Shorten the final line by one ASCII character.
        // Exercise separate requests under the 1024 UTF-16 unit limit.
        let (first, second) = text.split_at(text.match_indices('\n').nth(5).unwrap().0 + 1);
        assert_eq!(text.chars().count(), 1642);
        assert_eq!(text.matches('。').count(), 60);
        check(first, 0);
        check(second, 0);
    }

    #[test]
    fn command_handoff_sends_each_scalar_once_and_requires_a_stable_editor() {
        use Receiver::*;
        let mut observations = [Same, Pending, Editor(2), Same, Same, Same].into_iter();
        let mut sent = vec![];
        send_command(
            1,
            "LI😀NE",
            0,
            |_| Ok(observations.next().unwrap()),
            |window, keys| {
                let Keys::Text(text) = keys else { panic!() };
                sent.push((*window, text.to_owned()));
                Ok(())
            },
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(
            sent.iter().map(|(w, _)| *w).collect::<Vec<_>>(),
            [1, 1, 2, 2, 2]
        );
        assert_eq!(
            sent.into_iter().map(|(_, s)| s).collect::<String>(),
            "LI😀NE"
        );
        assert!(observations.next().is_none());
    }

    #[test]
    fn command_never_replays_after_an_unsafe_switch_timeout_or_uncertain_send() {
        use Receiver::*;
        for mode in 0..4 {
            let mut sends = 0;
            let mut polls = 0;
            let result = send_command(
                1,
                "LINE",
                12,
                |_| {
                    polls += 1;
                    match mode {
                        0 => Ok(Pending),
                        1 => Ok(Editor(polls + 1)),
                        2 => bail!("foreign or protected"),
                        _ => Ok(Same),
                    }
                },
                |_, _| {
                    sends += 1;
                    ensure!(mode != 3, "partial dispatch");
                    Ok(())
                },
                |_| Ok(()),
            );
            assert!(result.is_err());
            assert_eq!(sends, 1);
            assert!(polls <= 13);
        }
    }

    #[test]
    fn losing_the_editor_mid_suffix_never_resends_or_redirects_a_packet() {
        use Receiver::*;
        let mut seen = [Editor(2), Same, Editor(3)].into_iter();
        let mut sent = Vec::new();
        let result = send_command(
            1,
            "LINE",
            0,
            |_| Ok(seen.next().unwrap()),
            |window, keys| {
                let Keys::Text(text) = keys else { panic!() };
                sent.push((*window, text.to_owned()));
                Ok(())
            },
            |_| Ok(()),
        );
        assert!(result.is_err());
        assert_eq!(sent, [(1, "L".to_owned()), (2, "I".to_owned())]);
    }

    #[test]
    fn ascii_keeps_fast_path() {
        let text = "Aa1!?_".repeat(95);
        let text = &text[..566];
        let mut batches = typing(text, 0);
        assert!(matches!(batches.next(), Some((Keys::Text(s), 0)) if s == text));
        assert!(batches.next().is_none());
    }

    #[test]
    fn shifted_shortcuts_use_only_complete_scan_mappings_and_never_replay() {
        for plain in [
            &[VK_D][..],
            &[VK_CONTROL, VK_Z],
            &[VK_SHIFT, VK_TAB],
            &[VK_LWIN, VK_SHIFT, VK_D],
        ] {
            assert!(mapped_scans(plain, |_| panic!()).is_none());
        }
        let duplicate = [VK_SHIFT, VK_D];
        assert!(mapped_scans(&duplicate, |vk| (vk != VK_D).then_some(0x2a)).is_none());
        for invalid in [0, 0xe01d] {
            assert!(mapped_scans(&duplicate, |_| Some(invalid)).is_none());
        }
        for (keys, expected) in [
            (&duplicate[..], &[0x2a, 0x20][..]),
            (&[VK_CONTROL, VK_SHIFT, VK_Z], &[0x1d, 0x2a, 0x2c]),
        ] {
            let codes = mapped_scans(keys, |vk| match vk {
                VK_SHIFT => Some(0x2a),
                VK_CONTROL => Some(0x1d),
                VK_D => Some(0x20),
                VK_Z => Some(0x2c),
                _ => None,
            })
            .unwrap();
            assert_eq!(codes, expected);
            let mut calls = 0;
            let result = Keys::Chord(keys).send_with_options(Some(&codes), 0, |events| {
                calls += 1;
                if calls == 1 {
                    assert_eq!(events.len(), keys.len() * 2);
                    for (i, &s) in codes.iter().enumerate() {
                        let down = record(&events[i]);
                        let up = record(&events[events.len() - 1 - i]);
                        assert_eq!(
                            (down.wVk, down.wScan, down.dwFlags),
                            (0, s, KEYEVENTF_SCANCODE)
                        );
                        assert_eq!(
                            (up.wVk, up.wScan, up.dwFlags),
                            (0, s, KEYEVENTF_SCANCODE | KEYEVENTF_KEYUP)
                        );
                    }
                    return keys.len() - 1;
                }
                assert_eq!(events.len(), keys.len() - 1);
                for (event, &s) in events.iter().zip(codes[..keys.len() - 1].iter().rev()) {
                    let k = record(event);
                    assert_eq!(
                        (k.wScan, k.dwFlags),
                        (s, KEYEVENTF_SCANCODE | KEYEVENTF_KEYUP)
                    );
                }
                events.len()
            });
            assert!(result.is_err());
            assert_eq!(calls, 2);
        }
    }

    #[test]
    fn partial_input_only_releases_pressed_keys() {
        let mut calls = 0;
        let result = Keys::Text("😀").send(|events| {
            calls += 1;
            if calls == 1 {
                assert_eq!(events.len(), 4);
                return 1;
            }
            assert_eq!(events.len(), 1);
            let release = record(&events[0]);
            assert_eq!(release.wScan, 0xd83d);
            assert_eq!(release.dwFlags, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP);
            1
        });
        assert!(result.is_err());
        assert_eq!(calls, 2);

        let mut packets = Vec::new();
        let result = Keys::Chord(&[VK_CONTROL, VK_SHIFT, 65]).send(|events| {
            let n = if packets.is_empty() { 4 } else { events.len() };
            for event in &events[..n] {
                let k = record(event);
                packets.push((k.wVk, k.dwFlags));
            }
            n
        });
        assert!(result.is_err());
        assert_eq!(
            packets,
            [
                (VK_CONTROL, 0),
                (VK_SHIFT, 0),
                (65, 0),
                (65, KEYEVENTF_KEYUP),
                (VK_SHIFT, KEYEVENTF_KEYUP),
                (VK_CONTROL, KEYEVENTF_KEYUP)
            ]
        );
    }
}
