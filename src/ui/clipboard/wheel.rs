//! Route each wheel event before scrolling. NSH latches the listener that
//! took a burst, so changing Ctrl mid-burst must not rely on a new hit test.
use super::*;
use nsh_core::scroll::wheel_glide::{Glide, Notches};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Target {
    History,
    Preview,
}

type Segment = (Glide, Point<Points>);

pub(super) struct Flight {
    target: Target,
    start: Instant,
    segment: Segment,
    task: Spawned<()>,
}

fn vertical(y: f32) -> Point<Points> {
    point(px(0.0), px(y))
}

fn segment(target: Target, last: Option<Segment>, offset: f32, delta: f32, now: f64) -> Segment {
    let here = vertical(offset);
    if target == Target::History {
        // The same curve as wheel_momentum. WheelEvent carries system lines
        // but no notch count (0 = unknown). The list clamps its changing end.
        return Glide::notch(
            last,
            here,
            vertical(delta),
            Notches::new(0.0, now),
            now,
            |from, by| vertical((from.y.0 + by.y.0).max(0.0)),
        );
    }
    // Reading steps accumulate, without accelerating through a long image.
    if let Some((glide, old)) = last
        && now < glide.end()
        && (old.y.0 - offset) * delta > 0.0
    {
        let to = vertical((old.y.0 + delta).max(0.0));
        return (glide.retargeted(old, to, now), to);
    }
    let to = vertical((offset + delta).max(0.0));
    (Glide::new(here, to, now), to)
}

impl Board {
    pub(super) fn stop_wheel(self) {
        self.wheel_position.replace(None);
        if let Some(flight) = self.glide.replace(None) {
            flight.task.cancel();
        }
    }

    pub(super) fn stop_preview_wheel(self) {
        if self
            .glide
            .with(|g| g.as_ref().is_some_and(|f| f.target == Target::Preview))
        {
            self.stop_wheel();
        }
    }

    pub(super) fn wheel(self, event: &WheelEvent) {
        let preview = event.modifiers.ctrl && self.preview.with_untracked(Option::is_some);
        let target = if preview {
            Target::Preview
        } else {
            Target::History
        };
        let delta = event
            .delta
            .points(px(if preview { 40.0 } else { 16.0 }))
            .y
            .0;
        if delta == 0.0 {
            return;
        }
        self.scroll_step(target, delta, event.delta.precise());
        self.wheel_position
            .replace((!preview).then_some(event.page_position));
    }

    pub(super) fn side_scroll(self, e: &AuxClickEvent) {
        let delta = match e.button {
            AuxClickButton::Back => 180.0,
            AuxClickButton::Forward => -180.0,
            _ => return,
        };
        if self.preview.with_untracked(Option::is_some) {
            self.wheel_position.replace(None);
            self.scroll_step(Target::Preview, delta, false);
        }
    }

    fn scroll_step(self, target: Target, delta: f32, precise: bool) {
        if !untracked(|| self.interactive()) {
            return;
        }
        let offset = match target {
            Target::History => self.offset.get(),
            Target::Preview => self.preview_offset.get(),
        };
        // Precise touchpad deltas already include the system's inertia.
        if precise || reduce_motion() {
            self.stop_wheel();
            self.set_offset(target, vertical((offset + delta).max(0.0)));
            return;
        }
        let last = self.glide.replace(None);
        let start = last.as_ref().map_or_else(Instant::now, |f| f.start);
        let now = start.elapsed().as_secs_f64() * 1000.0;
        let prior = last
            .as_ref()
            .filter(|f| f.target == target)
            .map(|f| f.segment);
        let (curve, to) = segment(target, prior, offset, delta, now);
        // The panel owns one frame loop, even as the list recycles cards.
        let task = match last {
            Some(flight) => flight.task,
            None => self.owner.run(|| {
                spawn(async move {
                    loop {
                        next_frame().await;
                        if !self.advance_scroll() {
                            break;
                        }
                    }
                })
            }),
        };
        self.glide.replace(Some(Flight {
            target,
            start,
            segment: (curve, to),
            task,
        }));
        self.set_offset(target, curve.value(to, now));
    }

    fn advance_scroll(self) -> bool {
        let Some((target, (curve, to), now)) = self.glide.with(|g| {
            let f = g.as_ref()?;
            Some((
                f.target,
                f.segment,
                f.start.elapsed().as_secs_f64() * 1000.0,
            ))
        }) else {
            return false;
        };
        let active = untracked(|| self.interactive() && !reduce_motion());
        if active {
            self.set_offset(target, curve.value(to, now));
        }
        if !active || now >= curve.end() {
            self.glide.replace(None);
            return false;
        }
        true
    }

    fn set_offset(self, target: Target, at: Point<Points>) {
        match target {
            Target::History => self.list.scroll_to_offset(at.y, false),
            Target::Preview => self.preview_body.scroll_to(at, false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_glides_to_a_full_step_and_drops_momentum_on_reversal() {
        let mut flight = segment(Target::History, None, 60.0, 48.0, 0.0);
        let first = flight.0.value(flight.1, 0.0).y.0;
        assert!(first > 60.0 && first < 108.0);
        assert_eq!(flight.0.value(flight.1, flight.0.end()), vertical(108.0));
        for i in 1..5 {
            let now = f64::from(i) * 22.0;
            let here = flight.0.value(flight.1, now).y.0;
            flight = segment(Target::History, Some(flight), here, 48.0, now);
        }
        assert!(flight.1.y.0 > 60.0 + 5.0 * 48.0);
        let here = flight.0.value(flight.1, 100.0).y.0;
        let (_, to) = segment(Target::History, Some(flight), here, -48.0, 100.0);
        assert_eq!(to, vertical(here - 48.0));
        assert_eq!(
            segment(Target::History, None, 8.0, -48.0, 0.0).1,
            vertical(0.0)
        );
    }

    #[test]
    fn preview_accumulates_reading_steps_without_acceleration() {
        let first = segment(Target::Preview, None, 0.0, 180.0, 0.0);
        let here = first.0.value(first.1, 22.0).y.0;
        assert!(here > 0.0 && here < 180.0);
        let next = segment(Target::Preview, Some(first), here, 180.0, 22.0);
        assert_eq!(next.1, vertical(360.0));
        let back = segment(Target::Preview, Some(next), here, -180.0, 22.0);
        assert_eq!(back.1, vertical(0.0));
    }
}
