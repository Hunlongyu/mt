//! Choose one theme color per icon, shared by the halo and the particle backdrop.
use super::*;

impl Launcher {
    pub(super) fn glow_for(self, item: &Item) -> Memo<AdaptiveColor> {
        #[cfg(test)]
        if let Some(logo) = item.logo {
            let glow = self
                .glows
                .with(|cache| *cache.entry(logo.mark).or_insert_with(|| sample(logo)));
            return computed(move || glow);
        }
        let source = item.icon_source();
        computed(move || self.icons.get(&source).map_or(GOLD, |icon| icon.glow))
    }
}

#[cfg(test)]
fn sample(logo: model::Logo) -> AdaptiveColor {
    if uses_theme_ink(logo.mark) {
        // These marks are repainted dark on light and light on dark.
        return AdaptiveColor::new(CYAN.light, ACCENT.dark);
    }
    nsh_core::svg::rasterize(logo.svg.as_bytes(), 32)
        .map(|image| contrast(image.pixels.as_chunks().0, image.width as usize))
        .unwrap_or(ACCENT)
}

// Scan inward from the four sides. Interior holes and the size of the
// filled center do not affect the silhouette that touches the glow.
fn outline(pixels: &[[u8; 4]], width: usize) -> impl Iterator<Item = [u8; 4]> {
    let height = pixels.len() / width;
    let rows = (0..height).map(move |y| (y * width, 1, width));
    let columns = (0..width).map(move |x| (x, width, height));
    rows.chain(columns).flat_map(move |(start, step, len)| {
        let mut visible = (0..len)
            .map(|i| pixels[start + i * step])
            .filter(|p| p[3] >= 96);
        [visible.next(), visible.next_back()].into_iter().flatten()
    })
}

#[cfg(test)]
fn contrast(pixels: &[[u8; 4]], width: usize) -> AdaptiveColor {
    score(outline(pixels, width))
}

pub(in crate::ui::launcher) fn native(rgba: &[u8], width: usize) -> AdaptiveColor {
    // ImageSrc::rgba takes straight colors. Weight only the sampled rim by
    // alpha so it has the same representation as the rasterized SVG.
    score(outline(rgba.as_chunks().0, width).map(|[r, g, b, a]| {
        let premul = |v| ((u16::from(v) * u16::from(a) + 127) / 255) as u8;
        [premul(r), premul(g), premul(b), a]
    }))
}

fn score(rim: impl Iterator<Item = [u8; 4]>) -> AdaptiveColor {
    let mut penalty = [0.0_f32; EFFECT_COLORS.len()];
    let (mut coverage, mut luma, mut color_weight) = (0.0, 0.0, 0.0);
    for [r, g, b, a] in rim {
        // NSH returns premultiplied RGBA, so chroma already weights coverage.
        let [r, g, b, a] = [r, g, b, a].map(f32::from);
        coverage += a;
        luma += 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let chroma = r.max(g).max(b) - r.min(g).min(b);
        if chroma < 0.12 * a {
            continue;
        }
        color_weight += chroma;
        let hue = nsh_core::Rgba {
            r: r / a,
            g: g / a,
            b: b / a,
            a: 1.0,
        }
        .to_hsla()
        .h;
        for (cost, color) in penalty.iter_mut().zip(EFFECT_COLORS) {
            // Half a turn is complementary. Score each pixel separately so
            // a multicolor logo cannot average away two opposing hues.
            for h in [color.light.h, color.dark.h] {
                let error = 0.5 - (hue - h).abs();
                *cost += chroma * error * error;
            }
        }
    }
    // A few colored specks should not override a mostly neutral rim.
    if color_weight <= coverage * 0.12 {
        return if luma < coverage * 0.5 { CYAN } else { ACCENT };
    }
    let best = (0..penalty.len())
        .min_by(|&a, &b| penalty[a].total_cmp(&penalty[b]))
        .unwrap();
    EFFECT_COLORS[best]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn framed(rim: [u8; 4], center: [u8; 4]) -> AdaptiveColor {
        let mut pixels = [[0, 0, 0, 0]; 32 * 24];
        for y in 3..21 {
            for x in 2..30 {
                pixels[y * 32 + x] = if x == 2 || x == 29 || y == 3 || y == 20 {
                    rim
                } else {
                    center
                };
            }
        }
        contrast(&pixels, 32)
    }

    #[test]
    fn neutral_rim_controls_brightness_even_with_a_large_opposite_center() {
        let white = [255; 4];
        let black = [0, 0, 0, 255];
        assert_eq!(framed(white, black), ACCENT);
        assert_eq!(framed(black, white), CYAN);
        assert_eq!(framed(white, [0, 128, 255, 255]), ACCENT);
    }

    #[test]
    fn outer_color_wins_over_center_holes_and_transparent_padding() {
        let blue = [0, 64, 128, 128];
        assert_eq!(framed(blue, [255, 0, 0, 255]), GOLD);
        assert_eq!(framed(blue, [0; 4]), GOLD);
        assert_eq!(contrast(&[[0; 4]; 32], 8), ACCENT);
    }

    #[test]
    fn native_and_svg_icons_score_the_same_translucent_rim() {
        let mut pixels = [[255, 255, 255, 255]; 16];
        for i in [0, 1, 2, 3, 4, 7, 8, 11, 12, 13, 14, 15] {
            pixels[i] = [0, 128, 255, 128];
        }
        assert_eq!(
            native(pixels.as_flattened(), 4),
            framed([0, 64, 128, 128], [255; 4])
        );
    }

    #[test]
    fn multicolor_icon_avoids_both_opposing_hues() {
        let glow = contrast(&[[0, 128, 255, 255], [255, 127, 0, 255]], 2);
        assert!([PINK, MINT].contains(&glow));
    }

    #[test]
    fn samples_use_the_rendered_icon_colors() {
        let catalog = Catalog::sample();
        let logo_color =
            |i: usize| sample(catalog.active().slots[i].as_ref().unwrap().logo.unwrap());
        assert_eq!(logo_color(1), GOLD); // VS Code
        assert_eq!(logo_color(6), AdaptiveColor::new(CYAN.light, ACCENT.dark)); // GitHub
        assert_eq!(logo_color(11), PINK); // Spotify
        assert_eq!(logo_color(22), CYAN); // Git
    }
}
