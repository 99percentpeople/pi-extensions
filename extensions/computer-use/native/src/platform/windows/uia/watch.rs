//! UIA may call back on arbitrary threads, even after removal. The sink owns
//! only a coalescing wake channel. No sender, property payload or COM interface
//! is inspected or forwarded from a callback.
use super::{Desktop, Root, Selector, Window};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    ffi::c_void,
    mem::ManuallyDrop,
    sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel},
    time::Duration,
};
use windows::Win32::{
    System::{Com::SAFEARRAY, Variant::VARIANT},
    UI::Accessibility::*,
};
use windows_core::{HRESULT, IUnknown, IUnknown_Vtbl, Interface, Ref, implement, interface};

// IUIAutomationPropertyChangedEventHandler's [in] VARIANT is passed by
// value but remains owned by UIA. The generated 0.62 implementation thunk
// drops it on return (VariantClear). Use the same ABI with a borrowed payload.
#[interface("40cd37d4-c756-4b0c-8c6f-bddfeeb13b50")]
unsafe trait BorrowedPropertyHandler: IUnknown {
    fn notify(
        &self,
        sender: *mut c_void,
        id: UIA_PROPERTY_ID,
        value: ManuallyDrop<VARIANT>,
    ) -> HRESULT;
}

#[implement(BorrowedPropertyHandler, IUIAutomationStructureChangedEventHandler)]
struct Wake(SyncSender<()>);
impl BorrowedPropertyHandler_Impl for Wake_Impl {
    unsafe fn notify(
        &self,
        _: *mut c_void,
        _: UIA_PROPERTY_ID,
        _: ManuallyDrop<VARIANT>,
    ) -> HRESULT {
        let _ = self.0.try_send(());
        HRESULT(0)
    }
}
impl IUIAutomationStructureChangedEventHandler_Impl for Wake_Impl {
    fn HandleStructureChangedEvent(
        &self,
        _: Ref<IUIAutomationElement>,
        _: StructureChangeType,
        _: *const SAFEARRAY,
    ) -> windows_core::Result<()> {
        let _ = self.0.try_send(());
        Ok(())
    }
}

pub(in crate::platform) struct Watch {
    root: Root,
    wake: Receiver<()>,
    structure: IUIAutomationStructureChangedEventHandler,
    property: Option<IUIAutomationPropertyChangedEventHandler>,
}
impl Watch {
    pub fn subscribe(window: &str) -> Result<Self> {
        let root = Root::open(window)?;
        let (send, wake) = sync_channel(1);
        let structure: IUIAutomationStructureChangedEventHandler = Wake(send).into();
        let property = structure
            .cast::<IUIAutomationPropertyChangedEventHandler>()
            .context("Cannot initialize UIA notifications")?;
        unsafe {
            root.api
                .AddStructureChangedEventHandler(&root.element, TreeScope_Subtree, None, &structure)
                .context("Cannot subscribe to UIA structure changes")?;
        }
        // From this point Drop unhooks the first handler even if adding the
        // second fails, a baseline is already satisfied, or input is cancelled.
        let mut watch = Self {
            root,
            wake,
            structure,
            property: None,
        };
        let properties = [
            UIA_IsEnabledPropertyId,
            UIA_IsOffscreenPropertyId,
            UIA_BoundingRectanglePropertyId,
            UIA_NamePropertyId,
            UIA_AutomationIdPropertyId,
            UIA_ToggleToggleStatePropertyId,
            UIA_SelectionItemIsSelectedPropertyId,
        ];
        unsafe {
            watch
                .root
                .api
                .AddPropertyChangedEventHandlerNativeArray(
                    &watch.root.element,
                    TreeScope_Subtree,
                    None,
                    &property,
                    &properties,
                )
                .context("Cannot subscribe to UIA property changes")?;
        }
        watch.property = Some(property);
        Ok(watch)
    }
    pub fn sample(
        &self,
        d: &Desktop,
        selector: &Selector,
        gone: bool,
    ) -> Result<(bool, Window, Value)> {
        d.live()?;
        self.root.check()?;
        let tree = self.root.read(d, Some(selector), None)?;
        let (matched, item) = tree.condition(selector, gone)?;
        Ok((matched, self.root.check()?, json!(item)))
    }
    pub fn wait(&self, duration: Duration) -> Result<bool> {
        match self.wake.recv_timeout(duration) {
            Ok(()) => Ok(true),
            Err(RecvTimeoutError::Timeout) => Ok(false),
            Err(RecvTimeoutError::Disconnected) => anyhow::bail!("UIA event listener stopped"),
        }
    }
}
impl Drop for Watch {
    fn drop(&mut self) {
        // Register and remove on the same worker MTA. Don't remove another
        // client's handlers, and always try both removals on provider loss.
        unsafe {
            if let Some(property) = &self.property {
                let _ = self
                    .root
                    .api
                    .RemovePropertyChangedEventHandler(&self.root.element, property);
            }
            let _ = self
                .root
                .api
                .RemoveStructureChangedEventHandler(&self.root.element, &self.structure);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn callbacks_coalesce_ignore_borrowed_data_and_survive_late_delivery() {
        assert_eq!(
            BorrowedPropertyHandler::IID,
            IUIAutomationPropertyChangedEventHandler::IID
        );
        let (tx, rx) = sync_channel(1);
        let sink: IUIAutomationStructureChangedEventHandler = Wake(tx).into();
        let property = sink
            .cast::<IUIAutomationPropertyChangedEventHandler>()
            .unwrap();
        let value = VARIANT::from(windows_core::BSTR::from("untrusted label"));
        unsafe {
            for _ in 0..2 {
                property
                    .HandlePropertyChangedEvent(None, UIA_NamePropertyId, &value)
                    .unwrap();
            }
            rx.try_recv().unwrap();
            assert!(rx.try_recv().is_err());
            sink.HandleStructureChangedEvent(
                None,
                StructureChangeType_ChildrenInvalidated,
                std::ptr::null(),
            )
            .unwrap();
            rx.try_recv().unwrap();
            drop(rx);
            property
                .HandlePropertyChangedEvent(None, UIA_NamePropertyId, &value)
                .unwrap();
        }
    }
}
