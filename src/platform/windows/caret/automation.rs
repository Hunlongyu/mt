//! UI Automation for controls that draw their own caret. Only geometry is
//! queried. No text is requested, and no operation changes the selection.
use nsh_platform_windows::windows::{
    Win32::{
        Foundation::{LPARAM, RECT, WPARAM},
        System::{
            Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, SAFEARRAY},
            Ole::{
                SafeArrayDestroy, SafeArrayGetDim, SafeArrayGetElement, SafeArrayGetElemsize,
                SafeArrayGetLBound, SafeArrayGetUBound, SafeArrayGetVartype,
            },
            Variant::{VARIANT, VT_R8},
        },
        UI::{
            Accessibility::{
                CUIAutomation, CUIAutomation8, IUIAutomation, IUIAutomation2,
                IUIAutomationCacheRequest, IUIAutomationCondition, IUIAutomationElement,
                IUIAutomationFocusChangedEventHandler, IUIAutomationFocusChangedEventHandler_Impl,
                IUIAutomationTextPattern, IUIAutomationTextPattern2, IUIAutomationTextRange,
                TextPatternRangeEndpoint, TextPatternRangeEndpoint_End as END,
                TextPatternRangeEndpoint_Start as START, TextUnit_Character, TextUnit_Line,
                TreeScope_Descendants, UIA_ClassNamePropertyId, UIA_TextPattern2Id,
                UIA_TextPatternId,
            },
            WindowsAndMessaging::{
                GetClassNameW, OBJID_CLIENT, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_GETOBJECT,
            },
        },
    },
    core::{BOOL, Interface, Ref, implement},
};

// Chromium can defer its accessibility tree until a UIA client subscribes.
// The subscription is sufficient. Do not inspect or retain event senders.
#[implement(IUIAutomationFocusChangedEventHandler)]
struct FocusListener;

impl IUIAutomationFocusChangedEventHandler_Impl for FocusListener_Impl {
    fn HandleFocusChangedEvent(&self, _: Ref<IUIAutomationElement>) -> windows_core::Result<()> {
        Ok(())
    }
}

pub(super) struct Automation {
    client: IUIAutomation,
    patterns: IUIAutomationCacheRequest,
    wpf: Option<IUIAutomationCondition>,
    listener: Option<IUIAutomationFocusChangedEventHandler>,
}

impl Automation {
    pub(super) fn new() -> Option<Self> {
        // SAFETY: created, queried and dropped on the same MTA worker.
        unsafe {
            let client: IUIAutomation =
                CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)
                    .or_else(|_| CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER))
                    .ok()?;
            if let Ok(timed) = client.cast::<IUIAutomation2>() {
                let _ = timed.SetConnectionTimeout(300);
                let _ = timed.SetTransactionTimeout(300);
            }
            let patterns = client.CreateCacheRequest().ok()?;
            patterns.AddPattern(UIA_TextPatternId).ok()?;
            let _ = patterns.AddPattern(UIA_TextPattern2Id);
            let wpf = client
                .CreatePropertyCondition(UIA_ClassNamePropertyId, &VARIANT::from("WpfCaret"))
                .ok();
            let handler: IUIAutomationFocusChangedEventHandler = FocusListener.into();
            let listener = client
                .AddFocusChangedEventHandler(None, &handler)
                .ok()
                .map(|()| handler);
            Some(Self {
                client,
                patterns,
                wpf,
                listener,
            })
        }
    }

    pub(super) fn caret(&self) -> Option<RECT> {
        // SAFETY: each request gets the current focused element and its patterns
        // together. The cache request is reusable, the element is not.
        unsafe {
            for attempt in 0..2 {
                let element = self
                    .client
                    .GetFocusedElementBuildCache(&self.patterns)
                    .ok()?;
                let modern =
                    element.GetCachedPatternAs::<IUIAutomationTextPattern2>(UIA_TextPattern2Id);
                if let Ok(text) = &modern
                    && let Ok(range) = text.GetCaretRange(&mut BOOL::default())
                    && let Some(rect) = range_rect(&range)
                {
                    return Some(rect);
                }
                if let Ok(text) =
                    element.GetCachedPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
                {
                    if let Some(rect) = selection_rect(&text) {
                        return Some(rect);
                    }
                } else if attempt == 0 && modern.is_err() && activate_chromium(&element) {
                    continue;
                }
                let caret = element
                    .FindFirst(TreeScope_Descendants, self.wpf.as_ref()?)
                    .ok()?;
                return caret.CurrentBoundingRectangle().ok();
            }
            None
        }
    }
}

impl Drop for Automation {
    fn drop(&mut self) {
        if let Some(listener) = &self.listener {
            // SAFETY: unregister only our own successful subscription.
            unsafe {
                let _ = self.client.RemoveFocusChangedEventHandler(listener);
            }
        }
    }
}

fn activate_chromium(element: &IUIAutomationElement) -> bool {
    // SAFETY: WM_GETOBJECT takes only scalar arguments. Retry once after a
    // bounded request to the focused Chromium host, even if it returned zero.
    unsafe {
        let Ok(hwnd) = element.CurrentNativeWindowHandle() else {
            return false;
        };
        let mut class = [0u16; 32];
        let length = GetClassNameW(hwnd, &mut class) as usize;
        if !String::from_utf16_lossy(&class[..length]).starts_with("Chrome_WidgetWin") {
            return false;
        }
        let _ = SendMessageTimeoutW(
            hwnd,
            WM_GETOBJECT,
            WPARAM(0),
            LPARAM(OBJID_CLIENT.0 as isize),
            SMTO_ABORTIFHUNG,
            50,
            None,
        );
        true
    }
}

fn selection_rect(text: &IUIAutomationTextPattern) -> Option<RECT> {
    // SAFETY: use only selection geometry. For an extended selection, collapse
    // a private copy at its end so the highlighted block cannot become a caret.
    unsafe {
        let selections = text.GetSelection().ok()?;
        if selections.Length().ok()? == 0 {
            return None;
        }
        let range = selections.GetElement(0).ok()?;
        if range
            .CompareEndpoints(START, &range, END)
            .is_ok_and(|distance| distance != 0)
        {
            let end = range.Clone().ok()?;
            end.MoveEndpointByRange(START, &range, END).ok()?;
            return range_rect(&end);
        }
        range_rect(&range)
    }
}

fn range_rect(range: &IUIAutomationTextRange) -> Option<RECT> {
    if let Some(rect) = rectangle(range).and_then(|r| r.caret(None)) {
        return Some(rect);
    }
    // SAFETY: the range operations below only adjust private copies in the
    // same apartment. No call selects, scrolls or reads any text.
    unsafe {
        for (end, step, edge) in [(START, -1, END), (END, 1, START)] {
            let probe = range.Clone().ok()?;
            if probe.MoveEndpointByUnit(end, TextUnit_Character, step).ok() == Some(step)
                && let Some(rect) = rectangle(&probe).and_then(|r| r.caret(Some(edge)))
            {
                return Some(rect);
            }
        }
        let line = range.Clone().ok()?;
        line.ExpandToEnclosingUnit(TextUnit_Line).ok()?;
        rectangle(&line)?.caret(Some(END))
    }
}

struct Rectangles(*mut SAFEARRAY);

impl Drop for Rectangles {
    fn drop(&mut self) {
        // SAFETY: GetBoundingRectangles transfers one array to its caller.
        unsafe {
            let _ = SafeArrayDestroy(self.0);
        }
    }
}

struct Rect([f64; 4]);

fn rectangle(range: &IUIAutomationTextRange) -> Option<Rect> {
    // SAFETY: check the array's shape, element type, size and bounds before
    // copying a single [left, top, width, height] into initialized storage.
    unsafe {
        let raw = range.GetBoundingRectangles().ok()?;
        if raw.is_null() {
            return None;
        }
        let rects = Rectangles(raw);
        if SafeArrayGetDim(rects.0) != 1
            || SafeArrayGetVartype(rects.0).ok()? != VT_R8
            || SafeArrayGetElemsize(rects.0) as usize != size_of::<f64>()
        {
            return None;
        }
        let first = SafeArrayGetLBound(rects.0, 1).ok()?;
        let last = SafeArrayGetUBound(rects.0, 1).ok()?;
        // A wrapped line can contain several rectangles. The first complete
        // one suffices for the local edge. Reject malformed arrays.
        if last < first || (i64::from(last) - i64::from(first) + 1) % 4 != 0 {
            return None;
        }
        let mut values = [0.0_f64; 4];
        for (i, value) in values.iter_mut().enumerate() {
            SafeArrayGetElement(
                rects.0,
                &(first + i as i32),
                std::ptr::from_mut(value).cast(),
            )
            .ok()?;
        }
        Some(Rect(values))
    }
}

impl Rect {
    fn caret(self, edge: Option<TextPatternRangeEndpoint>) -> Option<RECT> {
        let [x, y, w, h] = self.0;
        if !x.is_finite()
            || !y.is_finite()
            || !(1.0..=512.0).contains(&h)
            || !w.is_finite()
            || w < 0.0
            || (edge.is_none() && w > 2.0 * h)
        {
            return None;
        }
        let left = if edge == Some(END) { x + w } else { x };
        let right = if edge.is_some() { left } else { x + w };
        Some(RECT {
            left: left.round() as i32,
            right: right.round() as i32,
            top: y.floor() as i32,
            bottom: (y + h).ceil() as i32,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_fallback_uses_its_end_without_treating_the_line_as_a_caret() {
        let bounds = [-860.0, 30.2, 620.0, 8.1];
        assert!(Rect(bounds).caret(None).is_none());
        let edge = Rect(bounds).caret(Some(END)).unwrap();
        assert_eq!(
            (edge.left, edge.right, edge.top, edge.bottom),
            (-240, -240, 30, 39)
        );
        assert!(Rect([10.0, 8.0, 0.0, 1.0]).caret(None).is_some());
    }

    #[test]
    fn collapsed_caret_and_neighbor_edges_use_physical_screen_points() {
        let caret = Rect([-18.5, 102.0, 0.0, 18.0]).caret(None).unwrap();
        assert_eq!(
            caret,
            RECT {
                left: -19,
                right: -19,
                top: 102,
                bottom: 120
            }
        );
        let before = Rect([41.0, 30.0, 9.0, 20.0]).caret(Some(END)).unwrap();
        let after = Rect([50.0, 30.0, 9.0, 20.0]).caret(Some(START)).unwrap();
        assert_eq!(before, after);
        assert_eq!(
            (after.left, after.right, after.top, after.bottom),
            (50, 50, 30, 50)
        );
        assert!(Rect([f64::NAN, 0.0, 0.0, 12.0]).caret(None).is_none());
        assert!(Rect([3.0, 0.0, 800.0, 12.0]).caret(None).is_none());
    }
}
