//! One burst for the icon highlighted by the pointer or keyboard. NSH shows
//! the final frame under reduced motion and disposes it when the highlight moves.
use super::*;
use std::hash::{BuildHasher, RandomState};

#[derive(Clone, Copy, PartialEq)]
struct Spark {
    x: f32,
    y: f32,
    color: AdaptiveColor,
    diameter: f32,
    duration: f32,
    delay: f32,
}

const RESTING: usize = 8;

// Sample once on entry, never on animation frames. Each layer covers the
// upper arc in sectors so the colors stay spread out and clear of the name.
fn pattern(seed: &RandomState) -> ([Spark; 6], [Spark; 12]) {
    let mut sample = 0_u32;
    let mut range = |min: f32, max: f32| {
        sample += 1;
        // Keep 24 bits so conversion to f32 cannot round the sample up to 1.
        let unit = (seed.hash_one(sample) >> 40) as f32 / 16_777_216.0;
        min + unit * (max - min)
    };
    let mut colors = EFFECT_COLORS;
    for i in (1..colors.len()).rev() {
        colors.swap(i, range(0.0, (i + 1) as f32) as usize);
    }
    let rays = std::array::from_fn(|i| {
        let angle = (-208.0 + i as f32 * 47.2 + range(-14.0, 14.0)).to_radians();
        let radius = range(27.0, 32.0);
        Spark {
            x: (angle.cos() * radius).clamp(-28.0, 28.0),
            y: (angle.sin() * radius).clamp(-22.0, 16.0),
            color: colors[i],
            diameter: range(1.7, 2.35),
            duration: range(400.0, 520.0),
            delay: range(0.0, 65.0),
        }
    });
    let dots = std::array::from_fn(|i| {
        let resting = i < RESTING;
        let degrees = if resting {
            -212.5 + i as f32 * 35.0 + range(-11.0, 11.0)
        } else {
            -185.0 + (i - RESTING) as f32 * 63.0 + range(-24.0, 24.0)
        };
        let angle = degrees.to_radians();
        let radius = range(26.0, 32.0);
        Spark {
            x: (angle.cos() * radius).clamp(-30.0, 30.0),
            y: (angle.sin() * radius).clamp(-24.0, 17.0),
            color: colors[(i + 2) % colors.len()],
            diameter: if resting {
                range(3.3, 4.8)
            } else {
                range(1.8, 3.0)
            },
            duration: range(560.0, 680.0),
            delay: range(0.0, 120.0),
        }
    });
    (rays, dots)
}

pub(super) fn burst(edge: f32, width: f32, glow: AdaptiveColor) -> View {
    let (rays, dots) = pattern(&RandomState::new());
    let scale = (edge / 38.0).min(width / 72.0);
    let travel = |p: Spark| {
        let path = |offset: f32| [offset * scale * 0.45, offset * scale];
        MotionSpec::new(
            KeyframeTiming::new(p.duration)
                .delay(p.delay)
                .easing(Easing::Bezier(0.12, 0.78, 0.22, 1.0)),
        )
        .values(MotionChannel::TranslateX, path(p.x))
        .values(MotionChannel::TranslateY, path(p.y))
    };
    let spark = |p: Spark, spec: MotionSpec| {
        view()
            .absolute()
            .size(px(p.diameter * scale))
            .rounded_full()
            .bg(p.color)
            .bind_motion(&nsh_core::element::motion().entering(spec))
    };
    view()
        .absolute()
        .inset(px(0.0))
        .items_center()
        .justify_center()
        .pointer_events(PointerEvents::None)
        .children([-10.0, 10.0].map(|x| {
            view()
                .absolute()
                .size(px(46.0 * scale))
                .translate_x(px(x * scale))
                .bg_radial()
                .gradient_from(glow.opacity(0.45))
                .gradient_from_position(percentage(0.22))
                .gradient_to(glow.opacity(0.0))
                .gradient_to_position(percentage(0.71))
        }))
        .children(rays.map(|p| {
            let angle = p.y.atan2(p.x).to_degrees();
            let flash = travel(p)
                .values(MotionChannel::Rotate, [angle, angle])
                .values(MotionChannel::ScaleX, [0.5, 3.8, 3.0, 0.3])
                .values(MotionChannel::Opacity, [0.0, 1.0, 1.0, 0.0]);
            spark(p, flash)
        }))
        .children(dots.into_iter().enumerate().map(|(i, p)| {
            let resting = if i < RESTING { 0.95 } else { 0.0 };
            let scatter = travel(p)
                .values(MotionChannel::Opacity, [0.0, 1.0, 1.0, resting])
                .values(MotionChannel::Scale, [0.45, 1.18, 0.96]);
            spark(p, scatter)
        }))
}

#[test]
fn hover_patterns_vary_between_entries_and_stay_within_the_tile() {
    let (_, first) = pattern(&RandomState::new());
    let mut varied = false;
    for _ in 0..64 {
        let seed = RandomState::new();
        let (rays, dots) = pattern(&seed);
        assert!(pattern(&seed) == (rays, dots));
        varied |= dots[..RESTING] != first[..RESTING];
        for p in rays.into_iter().chain(dots) {
            assert!(p.x.abs() <= 30.0 && (-24.0..=17.0).contains(&p.y));
            assert!(p.delay + p.duration <= 800.0);
        }
        for ray in rays {
            assert!(dots[..RESTING].iter().any(|dot| dot.color == ray.color));
        }
    }
    assert!(varied);
}
