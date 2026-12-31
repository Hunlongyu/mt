//! Category transitions share one timeline for the outgoing and incoming grids.
use super::*;

const SLIDE_EASING: Easing = Easing::Bezier(0.33, 0.81, 0.67, 1.0);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::ui) enum TabAnimation {
    #[default]
    #[serde(alias = "horizontal", alias = "vertical")]
    Push,
    SharedAxis,
    Cover,
    Fade,
    #[serde(alias = "zoom")]
    Indicator,
    None,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::ui) enum TabSpeed {
    #[default]
    Half,
    ThreeQuarters,
    Normal,
}

impl TabSpeed {
    pub(super) fn duration(self, ms: f32) -> f32 {
        match self {
            Self::Half => ms * 2.0,
            Self::ThreeQuarters => ms / 0.75,
            Self::Normal => ms,
        }
    }
}

impl TabAnimation {
    // X is signed so wrapping with the wheel keeps the requested direction.
    fn tracks(self, speed: TabSpeed, x: f32) -> Option<(MotionSpec, MotionSpec)> {
        use MotionChannel::{Opacity, TranslateX};
        let timing =
            |ms, easing| MotionSpec::new(KeyframeTiming::new(speed.duration(ms)).easing(easing));
        match self {
            Self::Push | Self::Cover => {
                let slide = || timing(220.0, SLIDE_EASING);
                let end = if self == Self::Push { -x } else { 0.0 };
                Some((
                    slide().values(TranslateX, [x, 0.0]),
                    slide().values(TranslateX, [0.0, end]),
                ))
            }
            Self::SharedAxis | Self::Fade => {
                let axis = self == Self::SharedAxis;
                let (duration, start, end) = if axis {
                    (190.0, 0.34, 0.53)
                } else {
                    (180.0, 0.42, 0.42)
                };
                let fade = || timing(duration, Easing::Bezier(0.333, 0.0, 0.667, 1.0));
                let mut incoming = fade().track(
                    Opacity,
                    [
                        Keyframe::new(0.0),
                        Keyframe::at(start, 0.0),
                        Keyframe::new(1.0),
                    ],
                );
                let mut outgoing = fade().track(
                    Opacity,
                    [
                        Keyframe::new(1.0),
                        Keyframe::at(end, 0.0),
                        Keyframe::new(0.0),
                    ],
                );
                if axis {
                    let dx = x.signum() * x.abs().min(48.0);
                    incoming = incoming.track(
                        TranslateX,
                        [
                            Keyframe::new(dx),
                            Keyframe::at(start, dx).ease(Easing::Bezier(0.333, 0.667, 0.667, 1.0)),
                            Keyframe::new(0.0),
                        ],
                    );
                    outgoing = outgoing.track(
                        TranslateX,
                        [
                            Keyframe::new(0.0).ease(Easing::Bezier(0.33, 0.5, 0.67, 0.9)),
                            Keyframe::at(end, -dx),
                            Keyframe::new(-dx),
                        ],
                    );
                }
                Some((incoming, outgoing))
            }
            Self::Indicator | Self::None => None,
        }
    }
}

// Two slots alternate roles. The visible grid keeps its existing icon views
// while it leaves, and the inactive slot is empty between transitions.
#[derive(Clone, Copy)]
struct Page {
    x: AnimatedValue,
    opacity: AnimatedValue,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Departure {
    group: Id,
    effect: TabAnimation,
    distance: f32,
    // On reversing a cover, slide the top page off the stationary page.
    uncover: bool,
}

impl Departure {
    fn exit_x(self) -> f32 {
        if self.effect == TabAnimation::Push || self.uncover {
            -self.distance
        } else {
            0.0
        }
    }

    fn reverse(self, from: Id, to: Id, distance: f32) -> Option<Self> {
        (self.group == to && self.distance == -distance).then_some(Self {
            group: from,
            distance,
            uncover: self.effect == TabAnimation::Cover && !self.uncover,
            ..self
        })
    }
}

#[derive(Clone, Copy)]
pub(in crate::ui) struct TabMotion {
    pages: [Page; 2],
    active: Signal<usize>,
    previous: Signal<Option<Departure>>,
    // Keep both visible grids mounted until the trailing edge clears the viewport.
    handoff: Signal<Option<(Id, Id, f32)>>,
    brightness: AnimatedValue,
    generation: Stored<u64>,
    owner: Owner,
}

impl TabMotion {
    pub(in crate::ui) fn new() -> Self {
        Self {
            pages: std::array::from_fn(|_| Page {
                x: animated_value(0.0),
                opacity: animated_value(1.0),
            }),
            active: signal(0),
            previous: signal(None),
            handoff: signal(None),
            brightness: animated_value(1.0),
            generation: stored(0),
            owner: Owner::current(),
        }
    }

    pub(super) fn settle(self) -> bool {
        if self.previous.get_untracked().is_none() {
            return false;
        }
        self.reset();
        true
    }

    pub(super) fn reset(self) {
        self.generation
            .replace(self.generation.get().wrapping_add(1));
        self.previous.set(None);
        self.handoff.set(None);
        for page in self.pages {
            page.x.set(0.0);
            page.opacity.set(1.0);
        }
        self.brightness.set(1.0);
    }

    pub(in crate::ui) fn play(
        self,
        (old, target): (Id, Id),
        animation: TabAnimation,
        speed: TabSpeed,
        distance: f32,
    ) {
        if reduce_motion() || distance == 0.0 {
            self.reset();
            return;
        }
        if let Some(previous) = self.previous.get_untracked()
            && previous.effect == animation
            && matches!(animation, TabAnimation::Push | TabAnimation::Cover)
            && old != target
        {
            let active = self.active.get_untracked();
            let handoff = self.handoff.get_untracked();
            let from = handoff.map_or(old, |(from, _, _)| from);
            if let Some(back) = previous.reverse(from, target, distance) {
                self.handoff.set(None);
                self.previous.set(Some(back));
                self.active.set(1 - active);
                self.glide(back, speed, 165.0);
            } else {
                // The category selection is already live. Coalesce further wheel
                // ticks into just the latest destination, never a queue of pages.
                self.handoff.set(Some((from, target, distance)));
                if handoff.is_none() {
                    self.glide(previous, speed, 32.0);
                }
            }
            return;
        }
        self.reset();
        let Some((incoming, outgoing)) = animation.tracks(speed, distance) else {
            return;
        };
        let index = self.active.get_untracked();
        let next = 1 - index;
        let mut tracks = Vec::new();
        for (spec, page, alpha) in [
            (outgoing, self.pages[index], self.pages[index].opacity),
            (incoming, self.pages[next], self.brightness),
        ] {
            for (channel, frames) in spec.tracks {
                let value = match channel {
                    MotionChannel::TranslateX => page.x,
                    MotionChannel::Opacity => alpha,
                    _ => unreachable!("unsupported grid channel"),
                };
                value.set(frames[0].value);
                tracks.push(Animation::keyframes(&value, frames, spec.timing));
            }
        }
        batch(|| {
            self.previous.set(Some(Departure {
                group: old,
                effect: animation,
                distance,
                uncover: false,
            }));
            self.active.set(next);
        });
        self.run(tracks, animation, speed);
    }

    // Timing starts at the compositor's live offsets. Both pages take the same
    // curve so their edges stay together, even on a second reversal.
    fn glide(self, page: Departure, speed: TabSpeed, ms: f32) {
        let active = self.active.get_untracked();
        let timing = Timing::new(speed.duration(ms), SLIDE_EASING);
        self.run(
            vec![
                Animation::timing(&self.pages[active].x, 0.0, timing),
                Animation::timing(&self.pages[1 - active].x, page.exit_x(), timing),
            ],
            page.effect,
            speed,
        );
    }

    fn run(self, tracks: Vec<Animation>, animation: TabAnimation, speed: TabSpeed) {
        let generation = self.generation.get().wrapping_add(1);
        self.generation.replace(generation);
        let end = Animation::parallel(tracks).start();
        // A tab or search result that initiated the switch can disappear before it ends.
        self.owner.run(|| {
            drop(spawn(async move {
                if end.await && self.generation.get() == generation {
                    self.previous.set(None);
                    if let Some((from, to, distance)) = self.handoff.get_untracked() {
                        self.handoff.set(None);
                        if from != to {
                            self.play((from, to), animation, speed, distance);
                        }
                    }
                }
            }))
        });
    }

    pub(in crate::ui) fn viewport(
        self,
        grid: impl Fn(Memo<Option<Id>>) -> View + Copy + 'static,
    ) -> View {
        let window = desktop::current_window();
        let dpi = animated_value(1.0);
        effect(move || {
            if let Some(state) = window.state() {
                dpi.set(state.scale_factor);
            }
        });
        // Fade a surface-coloured veil, keeping incoming text on its normal rendering
        // path. Making the grid translucent changes text rasterization on the last frame.
        let veil = self.brightness.interpolate(&[0.0, 1.0], &[1.0, 0.0]);
        view()
            .overflow_hidden()
            .children([0, 1].map(move |i| {
                let page = self.pages[i];
                // Snap icon and label together to a physical pixel on this display.
                let pixels = page.x.mul(&dpi).add(0.5);
                let offset = pixels.sub(&pixels.modulo(1.0)).div(&dpi);
                let active = move || self.active.get() == i;
                let old = computed(move || {
                    if active() {
                        self.handoff.get().map(|(from, _, _)| from)
                    } else {
                        self.previous.get().map(|p| p.group)
                    }
                });
                view()
                    .absolute()
                    .inset(px(0.0))
                    .z_index(move || {
                        if active() {
                            1
                        } else if self.previous.get().is_some_and(|p| {
                            p.uncover
                                || matches!(p.effect, TabAnimation::SharedAxis | TabAnimation::Fade)
                        }) {
                            3
                        } else {
                            0
                        }
                    })
                    .pointer_events(move || {
                        if active() {
                            PointerEvents::Auto
                        } else {
                            PointerEvents::None
                        }
                    })
                    .bind_translate_x(&offset)
                    .bind_opacity(&page.opacity)
                    .child(when(
                        move || active() || old.get().is_some(),
                        move || grid(old).bg(SURFACE),
                    ))
            }))
            .child(
                view()
                    .absolute()
                    .inset(px(0.0))
                    .z_index(2)
                    .pointer_events(PointerEvents::None)
                    .bg(SURFACE)
                    .bind_opacity(&veil),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use MotionChannel::{Opacity, TranslateX};
    use TabAnimation::{Cover, Fade, Push, SharedAxis};

    #[test]
    fn interrupted_slides_reuse_both_pages_and_settle_on_cancel() {
        let mut core = nsh_core::Core::new(nsh_core::ApproxTextEngine, size(px(320.0), px(516.0)));
        core.mount_root(&nsh_core::element::Root::of::<SlideCheck>());
        core.commit().unwrap();
    }

    #[component]
    fn SlideCheck() -> impl IntoElement {
        for effect in [Push, Cover] {
            let m = TabMotion::new();
            let slide = |from, to, distance| m.play((from, to), effect, TabSpeed::Half, distance);
            slide(1, 2, 320.0);
            let first = m.previous.get_untracked().unwrap();
            let slot = m.active.get_untracked();
            slide(2, 1, -320.0);
            let reverse = m.previous.get_untracked().unwrap();
            assert_eq!(m.active.get_untracked(), 1 - slot);
            assert_eq!(reverse.exit_x(), 320.0);
            assert_eq!(reverse.uncover, effect == Cover);
            slide(1, 2, 320.0);
            assert_eq!(m.previous.get_untracked(), Some(first));
            slide(2, 3, 320.0);
            slide(3, 4, 320.0);
            assert_eq!(m.handoff.get_untracked(), Some((2, 4, 320.0)));
            assert_eq!(m.active.get_untracked(), slot);
            assert!(m.settle());
            assert_eq!(m.handoff.get_untracked(), None);
            assert!(!m.settle());
        }
        view()
    }

    #[test]
    fn page_edges_meet_in_both_directions_and_cover_keeps_the_old_page_still() {
        for x in [-320.0, 396.0] {
            for animation in [Push, Cover] {
                let (incoming, outgoing) = animation.tracks(TabSpeed::default(), x).unwrap();
                assert!(incoming.start_values().eq([(TranslateX, x)]));
                assert!(outgoing.start_values().eq([(TranslateX, 0.0)]));
                assert_eq!(incoming.timing.duration_ms, 440.0);
                assert_eq!(incoming.timing, outgoing.timing);
                assert_eq!(incoming.tracks[0].1.last().unwrap().value, 0.0);
                assert_eq!(
                    outgoing.tracks[0].1.last().unwrap().value,
                    if animation == Push { -x } else { 0.0 }
                );
            }
        }
        for effect in [TabAnimation::Indicator, TabAnimation::None] {
            assert!(effect.tracks(TabSpeed::Half, 320.0).is_none());
        }
    }

    #[test]
    fn axis_moves_both_pages_and_fade_only_changes_brightness() {
        for (effect, ms) in [(SharedAxis, 190.0), (Fade, 180.0)] {
            for (speed, rate) in [
                (TabSpeed::Half, 0.5),
                (TabSpeed::ThreeQuarters, 0.75),
                (TabSpeed::Normal, 1.0),
            ] {
                let (incoming, outgoing) = effect.tracks(speed, -320.0).unwrap();
                assert_eq!(incoming.timing.duration_ms, ms / rate);
                assert!(incoming.start_values().any(|v| v == (Opacity, 0.0)));
                assert!(outgoing.start_values().any(|v| v == (Opacity, 1.0)));
                if effect == SharedAxis {
                    assert!(incoming.start_values().any(|v| v == (TranslateX, -48.0)));
                    assert_eq!(outgoing.tracks[1].1.last().unwrap().value, 48.0);
                } else {
                    assert_eq!((incoming.tracks.len(), outgoing.tracks.len()), (1, 1));
                }
            }
        }
    }
}
