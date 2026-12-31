use super::{Layer, Point, TRAIL_RGB, color};
use nsh_platform_windows::windows::{
    Win32::{
        Foundation::{POINT, SIZE},
        Graphics::Direct2D::{
            Common::{D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN},
            D2D1_CAP_STYLE_ROUND, D2D1_ELLIPSE, D2D1_LINE_JOIN_ROUND, D2D1_STROKE_STYLE_PROPERTIES,
            ID2D1DCRenderTarget,
        },
    },
    core::Result,
};
use windows_numerics::Vector2;

struct Trail {
    shaft: Vec<Vector2>,
    tip: Vector2,
    start_dot: bool,
    origin: POINT,
    size: SIZE,
}

impl Trail {
    fn fit(points: &[Point], scale: f32) -> Option<Self> {
        // Bound only the visible tail. Work relative to the tip to avoid
        // losing precision or overflowing on signed virtual-desktop positions.
        let tip = points.last()?;
        let mut shaft = vec![Vector2::zero()];
        let mut length = 0.0;
        let mut start_dot = true;
        for p in points.iter().rev().skip(1) {
            let next = Vector2::new(
                (i64::from(p.x) - i64::from(tip.x)) as f32,
                (i64::from(p.y) - i64::from(tip.y)) as f32,
            );
            let last = *shaft.last()?;
            let segment = last.distance(&next);
            if segment == 0.0 {
                continue;
            }
            if length + segment > 2500.0 {
                shaft.push(last + (next - last) * ((2500.0 - length) / segment));
                start_dot = false;
                length = 2500.0;
                break;
            }
            length += segment;
            shaft.push(next);
        }
        if length < 1.0 {
            return None;
        }
        shaft.reverse();

        // Use a span of the curve for the arrow, rather than the final
        // mouse delta, which often jitters sideways at button release.
        let mut head = (17.0 * scale).min(0.75 * length);
        while let Some(end) = shaft.pop() {
            let previous = *shaft.last()?;
            let segment = previous.distance(&end);
            if segment > head {
                shaft.push(end + (previous - end) * (head / segment));
                break;
            }
            head -= segment;
        }

        let mut lo = Vector2::zero();
        let mut hi = Vector2::zero();
        for p in &shaft {
            lo = Vector2::new(lo.X.min(p.X), lo.Y.min(p.Y));
            hi = Vector2::new(hi.X.max(p.X), hi.Y.max(p.Y));
        }
        let pad = (11.0 * scale).ceil();
        let offset = Vector2::new(pad - lo.X.floor(), pad - lo.Y.floor());
        for p in &mut shaft {
            *p = *p + offset;
        }
        Some(Self {
            shaft,
            tip: offset,
            start_dot,
            origin: POINT {
                x: tip.x.saturating_sub(offset.X as i32),
                y: tip.y.saturating_sub(offset.Y as i32),
            },
            size: SIZE {
                cx: (hi.X.ceil() + offset.X + pad) as i32,
                cy: (hi.Y.ceil() + offset.Y + pad) as i32,
            },
        })
    }

    fn draw(&self, target: &ID2D1DCRenderTarget, scale: f32) -> Result<()> {
        // SAFETY: geometry sinks consume the local coordinates synchronously.
        // Every brush and path is created for this render target and factory.
        unsafe {
            let factory = target.GetFactory()?;
            let brush = target.CreateSolidColorBrush(&color(TRAIL_RGB), None)?;
            let path = |points: &[Vector2], end| {
                let geometry = factory.CreatePathGeometry()?;
                let sink = geometry.Open()?;
                sink.BeginFigure(points[0], D2D1_FIGURE_BEGIN_FILLED);
                sink.AddLines(&points[1..]);
                sink.EndFigure(end);
                sink.Close()?;
                Ok::<_, windows_core::Error>(geometry)
            };
            let stroke = factory.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    miterLimit: 1.0,
                    ..Default::default()
                },
                None,
            )?;
            let line = path(&self.shaft, D2D1_FIGURE_END_OPEN)?;
            target.DrawGeometry(&line, &brush, 3.0 * scale, &stroke);
            if self.start_dot {
                target.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: self.shaft[0],
                        radiusX: 4.0 * scale,
                        radiusY: 4.0 * scale,
                    },
                    &brush,
                );
            }
            let base = *self.shaft.last().unwrap();
            let direction = self.tip - base;
            let side = Vector2::new(-direction.Y, direction.X) * 0.5;
            let arrow = path(
                &[self.tip, base - side, base + side],
                D2D1_FIGURE_END_CLOSED,
            )?;
            target.FillGeometry(&arrow, &brush, None);
        }
        Ok(())
    }
}

pub(super) fn paint(layer: &mut Layer, points: &[Point], scale: f32) -> Result<()> {
    if let Some(trail) = Trail::fit(points, scale) {
        layer.paint(trail.origin, trail.size, |target| trail.draw(target, scale))
    } else {
        *layer = Layer::default();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrow_ignores_last_pixel_wobble_on_negative_screen() {
        let points = [
            Point { x: -300, y: -400 },
            Point { x: -100, y: -400 },
            Point { x: -100, y: -399 },
        ];
        let trail = Trail::fit(&points, 1.5).unwrap();
        assert!(trail.start_dot);
        assert_eq!(trail.origin.x + trail.tip.X as i32, -100);
        assert_eq!(trail.origin.y + trail.tip.Y as i32, -399);
        assert_eq!(
            trail.tip - trail.shaft.last().unwrap(),
            Vector2::new(24.5, 1.0)
        );
    }

    #[test]
    fn clipping_bounds_the_bitmap_and_omits_a_false_start_dot() {
        let points = [
            Point {
                x: i32::MIN,
                y: i32::MIN,
            },
            Point {
                x: i32::MAX,
                y: i32::MAX,
            },
        ];
        let trail = Trail::fit(&points, 4.0).unwrap();
        assert!(!trail.start_dot);
        assert!(trail.size.cx * trail.size.cy < 4_000_000);
        assert!((trail.tip.distance(&trail.shaft[0]) - 2500.0).abs() < 0.01);
        assert!(Trail::fit(&[points[0]; 5], 1.0).is_none());
    }
}
