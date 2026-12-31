//! Short-lived, synchronous queries on the caret worker. No COM calls or
//! async waits while the worker shares the foreground thread's input queue.
use nsh_platform_windows::windows::Win32::{
    Foundation::{HWND, POINT, RECT},
    System::Threading::{AttachThreadInput, GetCurrentThreadId},
    UI::{
        HiDpi::GetDpiForWindow,
        Input::{
            Ime::{
                CANDIDATEFORM, CFS_EXCLUDE, COMPOSITIONFORM, HIMC, ImmGetCandidateWindow,
                ImmGetCompositionWindow, ImmGetContext, ImmReleaseContext,
            },
            KeyboardAndMouse::GetFocus,
        },
        WindowsAndMessaging::{GetCaretPos, MSG, PM_NOREMOVE, PeekMessageW, WM_USER},
    },
};

struct Attachment {
    worker: u32,
    target: u32,
}

impl Attachment {
    fn open(target: u32) -> Option<Self> {
        // SAFETY: initialize the worker's message queue without consuming a
        // message. A successful attachment is paired with Drop on this thread.
        unsafe {
            let worker = GetCurrentThreadId();
            if target == 0 || target == worker {
                return None;
            }
            let _ = PeekMessageW(&mut MSG::default(), None, WM_USER, WM_USER, PM_NOREMOVE);
            if !AttachThreadInput(worker, target, true).as_bool() {
                return None;
            }
            Some(Self { worker, target })
        }
    }
}

impl Drop for Attachment {
    fn drop(&mut self) {
        // SAFETY: only an attached thread pair produces a guard.
        unsafe {
            let _ = AttachThreadInput(self.worker, self.target, false);
        }
    }
}

struct ImeContext(HWND, HIMC);

impl Drop for ImeContext {
    fn drop(&mut self) {
        // SAFETY: this is the same window and borrowed context returned by IMM.
        unsafe {
            let _ = ImmReleaseContext(self.0, self.1);
        }
    }
}

pub(super) fn attached_caret(thread: u32, owner: HWND) -> Option<(HWND, RECT)> {
    let _attached = Attachment::open(thread)?;
    let mut pos = POINT::default();
    // SAFETY: the guard keeps GetFocus and GetCaretPos in the same input queue.
    let hwnd = unsafe {
        let hwnd = if owner.is_invalid() {
            GetFocus()
        } else {
            owner
        };
        if hwnd.is_invalid() {
            return None;
        }
        GetCaretPos(&mut pos).ok()?;
        hwnd
    };
    Some((hwnd, line_at(pos, 18)?))
}

pub(super) fn ime_caret(thread: u32) -> Option<(HWND, RECT)> {
    let _attached = Attachment::open(thread)?;
    // SAFETY: the context is released before detaching on every return path.
    // IMM only writes candidate/composition window placement into local forms.
    unsafe {
        let hwnd = GetFocus();
        if hwnd.is_invalid() {
            return None;
        }
        let himc = ImmGetContext(hwnd);
        if himc.is_invalid() {
            return None;
        }
        let _context = ImeContext(hwnd, himc);
        let height = line_height(GetDpiForWindow(hwnd));
        let mut candidate = CANDIDATEFORM::default();
        if ImmGetCandidateWindow(himc, 0, &mut candidate).as_bool()
            && let Some(rect) = candidate_line(candidate, height)
        {
            return Some((hwnd, rect));
        }
        let mut composition = COMPOSITIONFORM::default();
        if !ImmGetCompositionWindow(himc, &mut composition).as_bool() || composition.dwStyle == 0 {
            return None;
        }
        Some((hwnd, line_at(composition.ptCurrentPos, height)?))
    }
}

fn line_height(dpi: u32) -> i32 {
    let dpi = if dpi == 0 { 96 } else { dpi };
    ((18 * u64::from(dpi) + 48) / 96) as i32
}

fn candidate_line(form: CANDIDATEFORM, height: i32) -> Option<RECT> {
    if form.dwStyle == 0 {
        return None;
    }
    let area = form.rcArea;
    if form.dwStyle & CFS_EXCLUDE != 0 && area.bottom > area.top && area.right >= area.left {
        return Some(area);
    }
    // The candidate list begins below the line. Composition starts on it.
    line_at(form.ptCurrentPos, -height)
}

fn line_at(pos: POINT, offset: i32) -> Option<RECT> {
    if pos == POINT::default() {
        return None;
    }
    let other = pos.y.checked_add(offset)?;
    Some(RECT {
        left: pos.x,
        top: pos.y.min(other),
        right: pos.x.checked_add(2)?,
        bottom: pos.y.max(other),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_platform_windows::windows::Win32::UI::Input::Ime::CFS_CANDIDATEPOS;

    #[test]
    fn ime_exclusion_area_takes_precedence_over_candidate_position() {
        let form = CANDIDATEFORM {
            dwStyle: CFS_EXCLUDE,
            ptCurrentPos: POINT { x: 100, y: 80 },
            rcArea: RECT {
                left: 58,
                top: 31,
                right: 60,
                bottom: 54,
            },
            ..Default::default()
        };
        assert_eq!(candidate_line(form, 18), Some(form.rcArea));
    }

    #[test]
    fn candidate_and_composition_recover_the_same_line_at_125_percent() {
        let height = line_height(120);
        assert_eq!(height, 23);
        let form = CANDIDATEFORM {
            dwStyle: CFS_CANDIDATEPOS,
            ptCurrentPos: POINT { x: 0, y: 96 },
            ..Default::default()
        };
        let composition = line_at(POINT { x: 0, y: 73 }, height);
        assert_eq!(candidate_line(form, height), composition);
        assert_eq!(composition.unwrap().bottom, 96);
    }

    #[test]
    fn unpositioned_and_invalid_candidates_do_not_mask_composition() {
        let mut form = CANDIDATEFORM::default();
        assert!(candidate_line(form, 18).is_none());
        form.dwStyle = CFS_EXCLUDE;
        assert!(candidate_line(form, 18).is_none());
        form.ptCurrentPos.y = i32::MIN;
        assert!(candidate_line(form, 18).is_none());
        assert!(line_at(POINT { x: i32::MAX, y: 10 }, 18).is_none());
    }
}
