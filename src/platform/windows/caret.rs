//! Locate an insertion rectangle before MT takes focus. A normal Win32
//! caret can be resolved immediately. Cross-process providers run off the UI.
use super::{Anchor, Location, display_point};
use geometry::{Caret, Space, Viewport, physical};
use nsh_core::geometry::{Bounds, Points, point, size};
use nsh_platform_windows::windows::Win32::{
    Foundation::{HWND, RECT},
    System::Threading::GetCurrentProcessId,
    UI::WindowsAndMessaging::{
        GUITHREADINFO, GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId, IsIconic,
    },
};

mod automation;
mod geometry;
mod input;
mod msaa;
mod worker;

pub use worker::CaretLocator;

// Pass only an identity across threads. Each query obtains fresh, non-owning
// window handles on the thread which uses them.
#[derive(Clone, Copy, PartialEq, Eq)]
struct TargetId {
    foreground: usize,
    focus: usize,
    process: u32,
    thread: u32,
}

pub struct TextTarget {
    id: TargetId,
    foreground: HWND,
    info: GUITHREADINFO,
}

impl TextTarget {
    pub fn capture() -> Option<Self> {
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        let mut process = 0;
        // SAFETY: the functions only query window state and write to local
        // output buffers. The windows continue to belong to the foreground app.
        unsafe {
            let foreground = GetForegroundWindow();
            if foreground.is_invalid() || IsIconic(foreground).as_bool() {
                return None;
            }
            let thread = GetWindowThreadProcessId(foreground, Some(&mut process));
            if thread == 0 || process == GetCurrentProcessId() {
                return None;
            }
            GetGUIThreadInfo(thread, &mut info).ok()?;
            if info.hwndActive != foreground || !info.hwndMenuOwner.is_invalid() {
                return None;
            }
            let id = TargetId {
                foreground: foreground.0 as usize,
                focus: info.hwndFocus.0 as usize,
                process,
                thread,
            };
            Some(Self {
                id,
                foreground,
                info,
            })
        }
    }

    pub fn is_current(&self) -> bool {
        Self::capture().is_some_and(|now| self.id == now.id)
    }

    pub fn native_anchor(&self) -> Option<Anchor> {
        let owner = self.info.hwndCaret;
        let rect = physical(owner, self.info.rcCaret, Space::Client)?;
        let viewport = Viewport::capture(self.foreground, owner)?;
        anchor(viewport.accept(rect)?)
    }

    fn probe(&self, source: Source, uia: Option<&automation::Automation>) -> Option<RECT> {
        let thread = self.id.thread;
        let focus = self.info.hwndFocus;
        match source {
            Source::Attached => {
                let (owner, rect) = input::attached_caret(thread, self.info.hwndCaret)?;
                physical(owner, rect, Space::Client)
            }
            Source::Msaa => {
                let owner = if focus.is_invalid() {
                    self.foreground
                } else {
                    focus
                };
                physical(owner, msaa::caret(owner)?, Space::Screen)
            }
            Source::Ime => {
                let (owner, rect) = input::ime_caret(thread)?;
                physical(owner, rect, Space::Client)
            }
            Source::Automation => uia?.caret(),
            Source::Editor => physical(focus, msaa::focused_editable(focus)?, Space::Screen),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Attached,
    Msaa,
    Ime,
    Automation,
    Editor,
}

// A focused editor's origin is only an estimate. Use it after all sources of
// an actual insertion location, and skip invalid rectangles at every step.
fn locate(mut probe: impl FnMut(Source) -> Option<Caret>) -> Option<Caret> {
    [
        Source::Attached,
        Source::Msaa,
        Source::Ime,
        Source::Automation,
        Source::Editor,
    ]
    .into_iter()
    .find_map(&mut probe)
}

fn anchor(
    Caret {
        rect,
        position: middle,
    }: Caret,
) -> Option<Anchor> {
    // Use the same monitor for both corners at a mixed-DPI display seam.
    let (position, display) = display_point(middle)?;
    let units = |pixels: i32| Points(pixels as f32 / display.scale_factor);
    let caret = Bounds::new(
        point(
            position.x - units(middle.x - rect.left),
            position.y - units(middle.y - rect.top),
        ),
        size(units(rect.right - rect.left), units(rect.bottom - rect.top)),
    );
    Some(Anchor::new(Location::Caret(caret), &display))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_valid_provider_wins_without_invoking_the_rest() {
        let mut seen = Vec::new();
        let rect = RECT {
            left: 270,
            top: 135,
            right: 272,
            bottom: 153,
        };
        let hit = Caret {
            rect,
            position: geometry::center(rect),
        };
        let found = locate(|source| {
            seen.push(source);
            (source == Source::Ime).then_some(hit)
        });
        assert_eq!(found, Some(hit));
        assert_eq!(seen, [Source::Attached, Source::Msaa, Source::Ime]);
    }

    #[test]
    fn editor_origin_is_only_considered_after_automation() {
        let mut seen = Vec::new();
        assert!(
            locate(|source| {
                seen.push(source);
                None
            })
            .is_none()
        );
        assert_eq!(
            seen,
            [
                Source::Attached,
                Source::Msaa,
                Source::Ime,
                Source::Automation,
                Source::Editor
            ]
        );
    }
}
