//! MSAA geometry queries on the locator's COM worker. Coordinates are in
//! the target application's screen space, before conversion to physical pixels.
use nsh_platform_windows::windows::{
    Win32::{
        Foundation::{HWND, RECT},
        System::{
            Com::IDispatch,
            Variant::{VARIANT, VT_DISPATCH, VT_I4},
        },
        UI::{
            Accessibility::{AccessibleObjectFromWindow, IAccessible, ROLE_SYSTEM_TEXT},
            Controls::{STATE_SYSTEM_INVISIBLE, STATE_SYSTEM_OFFSCREEN, STATE_SYSTEM_UNAVAILABLE},
            WindowsAndMessaging::{
                CHILDID_SELF, OBJECT_IDENTIFIER, OBJID_CARET, OBJID_CLIENT, STATE_SYSTEM_READONLY,
            },
        },
    },
    core::Interface,
};

fn accessible(hwnd: HWND, id: OBJECT_IDENTIFIER) -> Option<IAccessible> {
    if hwnd.is_invalid() {
        return None;
    }
    let mut raw = std::ptr::null_mut();
    // SAFETY: the requested IID matches the returned interface. Transfer its
    // owned reference to the Windows binding immediately on success.
    unsafe {
        AccessibleObjectFromWindow(hwnd, id.0 as u32, &IAccessible::IID, &mut raw).ok()?;
        (!raw.is_null()).then(|| IAccessible::from_raw(raw))
    }
}

fn location(element: &IAccessible, child: &VARIANT) -> Option<RECT> {
    let (mut left, mut top, mut width, mut height) = (0, 0, 0, 0);
    // SAFETY: the child ID and output buffers live through the synchronous call.
    unsafe { element.accLocation(&mut left, &mut top, &mut width, &mut height, child) }.ok()?;
    if height <= 0 || width < 0 {
        return None;
    }
    Some(RECT {
        left,
        top,
        right: left.checked_add(width)?,
        bottom: top.checked_add(height)?,
    })
}

pub(super) fn caret(focus: HWND) -> Option<RECT> {
    let object = accessible(focus, OBJID_CARET)?;
    let mut rect = location(&object, &VARIANT::from(CHILDID_SELF as i32))?;
    rect.right = rect.right.max(rect.left.checked_add(2)?);
    Some(rect)
}

/// Last resort for editors that remove the caret while empty. Only use the
/// focused text control's origin, never its contents or the entire text box.
pub(super) fn focused_editable(focus: HWND) -> Option<RECT> {
    let client = accessible(focus, OBJID_CLIENT)?;
    // SAFETY: MSAA returns either a child ID or a dispatch interface. The
    // owned VARIANTs clear themselves, and cast obtains its own COM reference.
    let focused = unsafe { client.accFocus() }.ok()?;
    let (element, child) = match focused.vt() {
        VT_DISPATCH => (
            IDispatch::try_from(&focused)
                .ok()?
                .cast::<IAccessible>()
                .ok()?,
            VARIANT::from(CHILDID_SELF as i32),
        ),
        VT_I4 if i32::try_from(&focused).ok()? >= 0 => (client, focused),
        _ => return None,
    };
    // SAFETY: child is a VT_I4 ID relative to this live COM interface.
    let role = unsafe { element.get_accRole(&child) }.ok()?;
    if role.vt() != VT_I4 || u32::try_from(&role).ok()? != ROLE_SYSTEM_TEXT {
        return None;
    }
    let excluded = STATE_SYSTEM_READONLY
        | STATE_SYSTEM_INVISIBLE.0
        | STATE_SYSTEM_OFFSCREEN.0
        | STATE_SYSTEM_UNAVAILABLE.0;
    // Some providers expose a role without supporting the state query.
    if let Ok(state) = unsafe { element.get_accState(&child) }
        && state.vt() == VT_I4
        && u32::try_from(&state).ok()? & excluded != 0
    {
        return None;
    }
    let rect = location(&element, &child)?;
    if rect.right <= rect.left {
        return None;
    }
    Some(RECT {
        right: rect.left.checked_add(2)?,
        bottom: rect.top.checked_add(1)?,
        ..rect
    })
}
