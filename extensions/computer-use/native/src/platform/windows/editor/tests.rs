use super::*;
use anyhow::bail;

#[test]
fn only_known_multiline_editors_qualify() {
    let style = ES_MULTILINE | WS_CHILD as i32;
    for (class, expected) in [
        ("Edit", Kind::Edit),
        ("WindowsForms10.EDIT.app.0.123", Kind::Edit),
        ("RICHEDIT50W", Kind::RichEdit),
        ("WindowsForms10.RichEdit20W.app.0.456", Kind::RichEdit),
        ("RichEditD2DPT", Kind::RichEdit),
    ] {
        assert_eq!(classify(class, style).unwrap(), Some(expected));
        for flag in [ES_PASSWORD, ES_READONLY, WS_DISABLED as i32] {
            assert!(classify(class, style | flag).is_err());
        }
    }
    for name in [
        "CustomEdit",
        "Chrome_RenderWidgetHostHWND",
        "RichEdit20A",
        "RichEditD2DPTExtra",
        "WindowsForms10.FooEdit.app.0",
    ] {
        assert_eq!(classify(name, style).unwrap(), None);
    }
    assert_eq!(classify("Edit", WS_CHILD as i32).unwrap(), None);
    assert_eq!(classify("Edit", style | ES_NUMBER).unwrap(), None);
    assert!(classify("Edit", 0).is_err());
}

#[test]
fn insert_once_at_a_selection_in_a_long_document() {
    let line = format!("{}{}", "中文，English１２。".repeat(5), "X".repeat(71));
    let mut samples = vec![vec![line; 6].join("\n") + "\n"];
    let mut second = samples[0].clone();
    second.truncate(second.len() - 2);
    samples.push(second);
    assert_eq!(samples.concat().encode_utf16().count(), 1642);
    assert_eq!(samples.concat().matches('。').count(), 60);
    samples.push("😀\n\n中e\u{301}。\n".into());
    samples.push("a".repeat(1024));
    for eol in ["\r\n", "\r", "\n"] {
        for sample in &samples {
            let expected = sample.split('\n').collect::<Vec<_>>().join(eol);
            let mut calls = 0;
            replace(sample, eol, 70_010, 80_000, (70_001, 70_006), |wide| {
                calls += 1;
                let (&nul, body) = wide.split_last().unwrap();
                assert_eq!(nul, 0);
                assert_eq!(String::from_utf16(body).unwrap(), expected);
                let pos = 70_001 + body.len() as u32;
                Ok((pos, pos))
            })
            .unwrap();
            assert_eq!(calls, 1);
        }
    }
}

#[test]
fn refuse_overflow_before_writing_and_never_repeat_an_uncertain_edit() {
    replace("😀", "\r", 10, 10, (1, 3), |_| Ok((3, 3))).unwrap();
    for selection in [(0, 0), (2, 1), (5, 11)] {
        assert!(
            replace("😀", "\r", 10, 10, selection, |_| panic!(
                "must not write"
            ))
            .is_err()
        );
    }
    for reply in [None, Some((0, 0)), Some((1, 1)), Some((2, 3)), Some((4, 4))] {
        let mut writes = 0;
        let error = replace("中😀", "\r", 0, 100, (0, 0), |_| {
            writes += 1;
            let Some(pos) = reply else { bail!("timeout") };
            Ok(pos)
        })
        .unwrap_err();
        assert_eq!(writes, 1);
        assert!(!error.to_string().contains("中😀"));
    }
}
