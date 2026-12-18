use super::*;
use std::cell::{Cell, RefCell};

const OLD: &[&str] = &["rich", "html", "unicode", "locale", "ansi", "oem"];

#[derive(Default)]
struct Board {
    data: RefCell<Vec<&'static str>>,
    version: Cell<Option<u32>>,
    locked: Cell<bool>,
    fail_put: Cell<Option<&'static str>>,
}
struct Lock<'a>(&'a Board);
impl Drop for Lock<'_> {
    fn drop(&mut self) {
        // Windows can synthesize formats on CloseClipboard, even for plain text.
        self.0.version.set(self.0.version.get().map(|v| v + 1));
        self.0.locked.set(false);
    }
}
impl Locked for Lock<'_> {
    type Block = &'static str;
    fn snapshot(&self) -> Result<Vec<Self::Block>> {
        ensure!(
            !self.0.data.borrow().contains(&"unsupported"),
            "Unsupported"
        );
        Ok(self.0.data.borrow().clone())
    }
    fn clear(&self) -> Result<()> {
        self.0.data.borrow_mut().clear();
        self.0.version.set(Some(41));
        Ok(())
    }
    fn put(&self, block: Self::Block) -> Result<()> {
        ensure!(self.0.fail_put.get() != Some(block), "Write failed");
        self.0.data.borrow_mut().push(block);
        Ok(())
    }
}
impl Board {
    fn new(data: &[&'static str]) -> Self {
        Self {
            data: RefCell::new(data.to_vec()),
            ..Self::default()
        }
    }
    fn paste(
        &self,
        confirm: impl FnOnce() -> Result<()>,
        send: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        temporary(
            || {
                assert!(!self.locked.replace(true));
                Ok(Lock(self))
            },
            || self.version.get(),
            "temporary",
            || Ok(()),
            confirm,
            send,
        )
    }
}

#[test]
fn only_self_contained_rich_text_and_metadata_are_preservable() {
    for name in [
        "Rich Text Format",
        "HTML Format",
        "RTF As Text",
        "CanUploadToCloudClipboard",
    ] {
        assert!(registered_text(name));
    }
    for name in [
        "DataObject",
        "Ole Private Data",
        "PNG",
        "",
        "HTML Format custom",
    ] {
        assert!(!registered_text(name));
    }
}

#[test]
fn snapshot_is_restored_in_order_after_close_advances_the_version() {
    for old in [&[][..], &["unicode"][..], OLD] {
        let board = Board::new(old);
        let mut sends = 0;
        board
            .paste(
                || Ok(()),
                || {
                    assert!(!board.locked.get());
                    assert_eq!(board.version.get(), Some(42));
                    assert_eq!(*board.data.borrow(), ["temporary"]);
                    sends += 1;
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(sends, 1);
        assert_eq!(*board.data.borrow(), old);
    }
}

#[test]
fn rollback_on_focus_loss_write_error_or_uncertain_shortcut_never_replays() {
    let board = Board::new(OLD);
    board.fail_put.set(Some("temporary"));
    let err = board.paste(|| panic!(), || panic!()).unwrap_err();
    assert!(err.to_string().contains("Ctrl+V not sent"));
    assert_eq!(*board.data.borrow(), OLD);
    board.fail_put.set(None);
    let err = board
        .paste(|| bail!("Focus changed"), || panic!())
        .unwrap_err();
    assert!(
        err.to_string()
            .contains("Clipboard restored. Ctrl+V not sent")
    );
    assert_eq!(*board.data.borrow(), OLD);
    let mut sends = 0;
    let err = board
        .paste(
            || Ok(()),
            || {
                sends += 1;
                bail!("Cancelled")
            },
        )
        .unwrap_err();
    assert!(
        err.to_string()
            .contains("Clipboard restored. Ctrl+V may have been sent")
    );
    assert_eq!(sends, 1);
    assert_eq!(*board.data.borrow(), OLD);
}

#[test]
fn refuse_unsupported_before_mutation_and_restore_other_formats_on_partial_failure() {
    let board = Board::new(&["unsupported"]);
    assert!(board.paste(|| panic!(), || panic!()).is_err());
    assert_eq!(board.version.get(), None);
    assert_eq!(*board.data.borrow(), ["unsupported"]);
    let board = Board::new(OLD);
    board.fail_put.set(Some("html"));
    let err = board.paste(|| Ok(()), || Ok(())).unwrap_err();
    assert!(err.to_string().contains("not restored"));
    assert_eq!(
        *board.data.borrow(),
        ["rich", "unicode", "locale", "ansi", "oem"]
    );
}

#[test]
fn loss_of_ownership_or_changed_version_never_overwrites_new_content() {
    for version in [None, Some(43)] {
        for after in [false, true] {
            let board = Board::new(OLD);
            let change = || {
                board.data.replace(vec!["user"]);
                board.version.set(version);
                Ok(())
            };
            let err = if after {
                board.paste(|| Ok(()), change)
            } else {
                board.paste(change, || panic!())
            }
            .unwrap_err();
            assert!(err.to_string().contains("not overwritten"));
            assert_eq!(*board.data.borrow(), ["user"]);
        }
    }
}
