//! Window steps in logical pixels. The fixed height includes the bottom tabs.
pub const MIN: u16 = 3;
pub const MAX: u16 = 20;
pub const DEFAULT: (u16, u16) = (4, 6);

struct Axis {
    fixed: f32,
    step: f32,
}

const X: Axis = Axis {
    fixed: 16.0,
    step: 76.0,
};
const Y: Axis = Axis {
    fixed: 36.0,
    step: 80.0,
};

impl Axis {
    fn length(&self, count: u16) -> f32 {
        self.fixed + self.step * f32::from(count)
    }

    fn nearest(&self, length: f32) -> u16 {
        (((length - self.fixed) / self.step).round() as u16).clamp(MIN, MAX)
    }

    fn fit(&self, available: f32) -> f32 {
        let count = ((available - self.fixed) / self.step).floor() as u16;
        self.length(count.clamp(MIN, MAX)).min(available)
    }

    fn snap(&self, proposed: i32, limit: i32, dpi: u32) -> i32 {
        let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
        let pixels = |n| (self.length(n) * scale).round() as i32;
        let mut count = self.nearest(proposed as f32 / scale);
        // Test the rounded physical size, including half-pixel DPI boundaries.
        while count > MIN && pixels(count) > limit {
            count -= 1;
        }
        pixels(count)
    }
}

pub fn snap_width(proposed_px: i32, max_px: i32, dpi: u32) -> i32 {
    X.snap(proposed_px, max_px, dpi)
}

pub fn snap_height(proposed_px: i32, max_px: i32, dpi: u32) -> i32 {
    Y.snap(proposed_px, max_px, dpi)
}

pub fn dimensions(cols: u16, rows: u16) -> (f32, f32) {
    (X.length(cols), Y.length(rows))
}

pub fn shape(w: f32, h: f32) -> (u16, u16) {
    (X.nearest(w), Y.nearest(h))
}

pub fn fit(w: f32, h: f32) -> (f32, f32) {
    (X.fit(w), Y.fit(h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_step_changes_only_one_row_or_column() {
        assert_eq!(dimensions(4, 6), (320.0, 516.0));
        assert_eq!(dimensions(5, 6), (396.0, 516.0));
        assert_eq!(dimensions(4, 5), (320.0, 436.0));
        assert_eq!(shape(396.0, 436.0), (5, 5));
        assert_eq!(snap_width(357, 1920, 96), 320);
        assert_eq!(snap_width(358, 1920, 96), 396);
        assert_eq!(snap_height(475, 1080, 96), 436);
        assert_eq!(snap_height(476, 1080, 96), 516);
    }

    #[test]
    fn fits_whole_cells_at_fractional_dpi_and_work_area_edges() {
        assert_eq!(fit(300.0, 400.0), (244.0, 356.0));
        assert_eq!(snap_width(510, 494, 120), 400);
        assert_eq!(snap_width(510, 495, 120), 495);
        assert_eq!(snap_height(740, 740, 144), 654);
        for n in MIN..=MAX {
            let (w, h) = dimensions(n, n);
            assert_eq!(shape(w, h), (n, n));
            assert_eq!(fit(w, h), (w, h));
        }
    }
}
