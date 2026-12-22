//! Windows UI Automation (`IUIAutomation`) reader for focused text controls.

use std::cell::RefCell;

use draftback_core::DEFAULT_MAX_SNAPSHOT_BYTES;
use windows::Win32::Foundation::E_ACCESSDENIED;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationTextPattern,
    IUIAutomationValuePattern, UIA_ComboBoxControlTypeId, UIA_DocumentControlTypeId,
    UIA_EditControlTypeId, UIA_TextPatternId, UIA_ValuePatternId,
};
use windows::core::Interface;

#[derive(Debug, Default)]
pub(crate) struct UiaReadResult {
    pub control_type: Option<String>,
    pub class_name: Option<String>,
    pub is_password: bool,
    pub value_settable: bool,
    pub text: Option<String>,
    pub access_denied: bool,
}

thread_local! {
    static TLS_UIA: RefCell<Option<IUIAutomation>> = const { RefCell::new(None) };
}

fn with_automation<F, R>(f: F) -> Option<R>
where
    F: FnOnce(&IUIAutomation) -> R,
{
    TLS_UIA.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            unsafe {
                // Ignore RPC_E_CHANGED_MODE if the thread already initialized COM in another mode.
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                if let Ok(uia) =
                    CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
                {
                    *slot = Some(uia);
                }
            }
        }
        slot.as_ref().map(f)
    })
}

pub(crate) fn read_focused_element() -> UiaReadResult {
    with_automation(|uia| {
        let focused = match unsafe { uia.GetFocusedElement() } {
            Ok(el) => el,
            Err(err) => {
                return UiaReadResult {
                    access_denied: err.code() == E_ACCESSDENIED,
                    ..UiaReadResult::default()
                };
            }
        };

        read_element(&focused)
    })
    .unwrap_or_default()
}

fn read_element(el: &IUIAutomationElement) -> UiaReadResult {
    let is_password = unsafe { el.CurrentIsPassword() }
        .map(|b| b.as_bool())
        .unwrap_or(false);

    let control_type_id = unsafe { el.CurrentControlType() }.ok();
    let control_type = control_type_id.map(control_type_name);
    let class_name = unsafe { el.CurrentClassName() }
        .ok()
        .map(|b| b.to_string())
        .filter(|s| !s.is_empty());

    // Privacy-first: never read ValuePattern or TextPattern from password controls.
    if is_password {
        return UiaReadResult {
            control_type,
            class_name,
            is_password: true,
            value_settable: false,
            text: None,
            access_denied: false,
        };
    }

    let is_text_control = control_type_id.is_some_and(|id| {
        id == UIA_EditControlTypeId
            || id == UIA_DocumentControlTypeId
            || id == UIA_ComboBoxControlTypeId
    });

    let mut value_settable = false;
    let mut text = None;

    if let Ok(pattern_unk) = unsafe { el.GetCurrentPattern(UIA_ValuePatternId) }
        && let Ok(value_pattern) = pattern_unk.cast::<IUIAutomationValuePattern>()
    {
        let is_read_only = unsafe { value_pattern.CurrentIsReadOnly() }
            .map(|b| b.as_bool())
            .unwrap_or(false);
        value_settable = !is_read_only;

        if (value_settable || is_text_control)
            && let Ok(bstr) = unsafe { value_pattern.CurrentValue() }
        {
            text = Some(bstr.to_string());
        }
    }

    if text.is_none()
        && is_text_control
        && let Ok(pattern_unk) = unsafe { el.GetCurrentPattern(UIA_TextPatternId) }
        && let Ok(text_pattern) = pattern_unk.cast::<IUIAutomationTextPattern>()
        && let Ok(range) = unsafe { text_pattern.DocumentRange() }
        && let Ok(bstr) =
            unsafe { range.GetText(i32::try_from(DEFAULT_MAX_SNAPSHOT_BYTES).unwrap_or(65536)) }
    {
        value_settable = true;
        text = Some(bstr.to_string());
    }

    UiaReadResult {
        control_type,
        class_name,
        is_password,
        value_settable,
        text,
        access_denied: false,
    }
}

fn control_type_name(id: windows::Win32::UI::Accessibility::UIA_CONTROLTYPE_ID) -> String {
    if id == UIA_EditControlTypeId {
        "Edit".to_string()
    } else if id == UIA_DocumentControlTypeId {
        "Document".to_string()
    } else if id == UIA_ComboBoxControlTypeId {
        "ComboBox".to_string()
    } else {
        format!("ControlType({})", id.0)
    }
}
