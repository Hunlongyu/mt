//! Match complete strokes against the configured keypad directions. Screen Y grows down.
//! Mouse samples stay in physical pixels. Only shape comparisons remove translation and scale.
use super::{MAX_SAMPLES, Point};
use std::ops::{Add, Mul, Sub};

const DIRECTIONS: &[u8] = b"63214789";
const MIN_SCORE: f64 = 82.0;
const MIN_LEAD: f64 = 6.0;
const PRECISE_SCORE: u8 = 92;
const MAX_CORNERS: usize = 64;

fn pixel_threshold(threshold: u32) -> f64 {
    // The settings limit is 200 logical pixels at up to 8× display scaling.
    f64::from(threshold.clamp(5, 1600))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Analysis {
    /// Accepted rule only. A close runner-up or an unfinished stroke has no winner.
    pub path: Option<String>,
    /// Best candidate's similarity before ambiguity and safety checks.
    pub score: u8,
    pub reason: &'static str,
}

fn valid_key(key: &str) -> bool {
    (1..=15).contains(&key.len())
        && key.bytes().all(|d| DIRECTIONS.contains(&d))
        && key.as_bytes().windows(2).all(|pair| pair[0] != pair[1])
}

fn sector(digit: u8) -> usize {
    DIRECTIONS.iter().position(|&d| d == digit).unwrap()
}

/// Advisory only. A short stroke can be an intentional prefix of a longer one.
pub fn similar_paths(a: &str, b: &str) -> bool {
    if !valid_key(a) || !valid_key(b) {
        return false;
    }
    if a.starts_with(b) || b.starts_with(a) {
        return true;
    }
    if a.len() != b.len() {
        return false;
    }
    let mut differences = 0;
    for (x, y) in a.bytes().zip(b.bytes()) {
        match sector(x).abs_diff(sector(y)) {
            0 => {}
            1 | 7 => differences += 1, // ↗ and → straddle the angle origin.
            _ => return false,
        }
    }
    // A narrow chevron and a near-retrace may differ on both arms (↘↗ vs ↓↑).
    let retrace = |key: &str| sector(key.as_bytes()[0]).abs_diff(sector(key.as_bytes()[1])) == 4;
    differences == 1 || (a.len() == 2 && retrace(a) != retrace(b))
}

#[derive(Clone, Copy, Debug, Default)]
struct Vector(f64, f64);

impl Add for Vector {
    type Output = Self;
    fn add(self, rhs: Self) -> Self {
        Self(self.0 + rhs.0, self.1 + rhs.1)
    }
}

impl Sub for Vector {
    type Output = Self;
    fn sub(self, rhs: Self) -> Self {
        Self(self.0 - rhs.0, self.1 - rhs.1)
    }
}

impl Mul<f64> for Vector {
    type Output = Self;
    fn mul(self, factor: f64) -> Self {
        Self(self.0 * factor, self.1 * factor)
    }
}

impl Vector {
    fn between(a: Point, b: Point) -> Self {
        Self(
            f64::from(b.x) - f64::from(a.x),
            f64::from(b.y) - f64::from(a.y),
        )
    }

    fn dot(self, other: Self) -> f64 {
        self.0 * other.0 + self.1 * other.1
    }

    fn cross(self, other: Self) -> f64 {
        self.0 * other.1 - self.1 * other.0
    }

    fn length(self) -> f64 {
        self.dot(self).sqrt()
    }

    fn angle(self) -> f64 {
        self.1.atan2(self.0).to_degrees()
    }

    fn residual_squared(self, p: Self) -> f64 {
        let projection = if self.dot(self) == 0.0 {
            0.0
        } else {
            (self.dot(p) / self.dot(self)).clamp(0.0, 1.0)
        };
        let d = p - self * projection;
        d.dot(d)
    }
}

fn separation(degrees: f64) -> f64 {
    ((degrees + 180.0).rem_euclid(360.0) - 180.0).abs()
}

fn turn_distance(leg: Vector, threshold: f64) -> f64 {
    (0.2 * leg.length()).clamp(threshold, 6.0 * threshold)
}

// Iterative Douglas–Peucker subdivision. Limit all splits, even when tiny segments
// would later coalesce, and reject the entire stroke on overflow.
fn segments(points: &[Point], threshold: f64) -> Option<Vec<Vector>> {
    let (mut lo, mut hi) = (points[0], points[0]);
    for p in points {
        lo.x = lo.x.min(p.x);
        lo.y = lo.y.min(p.y);
        hi.x = hi.x.max(p.x);
        hi.y = hi.y.max(p.y);
    }
    let tolerance =
        (Vector::between(lo, hi).length() * 0.025).clamp(0.3 * threshold, 0.9 * threshold);
    let mut remaining = vec![points];
    let mut corners = 2;
    let mut legs: Vec<Vector> = Vec::new();
    while let Some(span) = remaining.pop() {
        let mut leg = Vector::between(span[0], span[span.len() - 1]);
        let mut worst = tolerance * tolerance;
        let mut corner = None;
        for (i, &p) in span.iter().enumerate().skip(1).take(span.len() - 2) {
            let error = leg.residual_squared(Vector::between(span[0], p));
            if error > worst {
                worst = error;
                corner = Some(i);
            }
        }
        if let Some(i) = corner {
            corners += 1;
            if corners > MAX_CORNERS {
                return None;
            }
            remaining.push(&span[i..]);
            remaining.push(&span[..=i]);
            continue;
        }
        // Fold short hooks and nearly straight sections into the new leg. Leave
        // the last segment intact until we know which continuations are bound.
        while let Some(&last) = legs.last() {
            let needed = match legs.as_slice() {
                [.., prev, _] => turn_distance(*prev, threshold),
                _ => threshold,
            };
            if last.length() >= needed && separation(last.angle() - leg.angle()) >= 25.0 {
                break;
            }
            leg = last + leg;
            legs.pop();
        }
        legs.push(leg);
    }
    Some(legs)
}

// A short 45° turn can fit inside the simplification tolerance on long strokes.
fn split_tail(points: &[Point], legs: &mut Vec<Vector>, threshold: f64) -> Option<Vector> {
    let last = *legs.last()?;
    if last.length() < threshold {
        legs.pop();
        return None;
    }
    if let [.., previous, _] = legs.as_slice()
        && last.length() < turn_distance(*previous, threshold)
    {
        return legs.pop();
    }
    let &end = points.last()?;
    let i = points
        .iter()
        .rposition(|&p| Vector::between(p, end).length() >= threshold)?;
    let tail = Vector::between(points[i], end);
    let prefix = last - tail;
    if prefix.length() >= threshold
        && tail.length() < turn_distance(prefix, threshold)
        && separation(tail.angle() - prefix.angle()) >= 30.0
        && points[i..].iter().all(|&p| {
            tail.residual_squared(Vector::between(points[i], p)) <= (0.2 * threshold).powi(2)
        })
    {
        *legs.last_mut()? = prefix;
        return Some(tail);
    }
    None
}

// The default ↘ deletes, while ↘↗ refreshes. Even below the normal turn threshold,
// guard a visible upward reversal at the tip of a V. Inspect raw samples so that
// a long first arm cannot smooth away that evidence.
pub(super) fn started_refresh(points: &[Point], threshold: f64) -> bool {
    let end = *points.last().unwrap();
    let tip = *points.iter().max_by_key(|p| p.y).unwrap();
    let tail = Vector::between(tip, end);
    tail.0 >= 0.2 * threshold && -tail.1 >= 0.3 * threshold && tail.length() >= 0.5 * threshold
}

// A brief arc at the vertex may connect two straight arms. Also score the original
// path so an intentional horizontal middle leg can still win as its own binding.
fn join_corners(mut legs: Vec<Vector>) -> Vec<Vector> {
    let mut i = 1;
    while i + 1 < legs.len() {
        let (a, bridge, b) = (legs[i - 1], legs[i], legs[i + 1]);
        let divisor = a.cross(b);
        let width = bridge.length();
        if width <= 0.3 * a.length().min(b.length())
            && divisor.abs() > 0.01 * a.length() * b.length()
        {
            // Solve bridge = x * a + y * b for the two extensions to the intersection.
            let x = bridge.cross(b) / divisor;
            let y = a.cross(bridge) / divisor;
            if x > 0.0 && y > 0.0 && (x * a.length()).max(y * b.length()) <= width * 1.5 {
                legs[i - 1] = a * (1.0 + x);
                legs[i + 1] = b * (1.0 + y);
                legs.remove(i);
                continue;
            }
        }
        i += 1;
    }
    legs
}

// A narrow V can quantize to ↓↑. Require both arms to advance along one axis
// and reverse along the other, with enough width and depth to distinguish a retrace.
fn chevron(legs: &[Vector], threshold: f64) -> Option<([u8; 2], f64)> {
    let &[a, b] = legs else { return None };
    let (u, v, h, k) = if a.0 * b.0 > 0.0 && a.1 * b.1 < 0.0 {
        (a.0.abs(), b.0.abs(), a.1.abs(), b.1.abs())
    } else if a.1 * b.1 > 0.0 && a.0 * b.0 < 0.0 {
        (a.1.abs(), b.1.abs(), a.0.abs(), b.0.abs())
    } else {
        return None;
    };
    let ramp = |x: f64, lo: f64, hi: f64| ((x - lo) / (hi - lo)).clamp(0.0, 1.0);
    let confidence = ramp(u.min(v) / threshold, 0.4, 1.5)
        .min(ramp(h.min(k) / threshold, 0.5, 2.0))
        .min(ramp((u + v) / h.max(k), 0.12, 0.34))
        .min(ramp(h.min(k) / h.max(k), 0.15, 0.6));
    let key = [a, b].map(|Vector(x, y)| match (x > 0.0, y > 0.0) {
        (true, true) => b'3',
        (true, false) => b'9',
        (false, true) => b'1',
        (false, false) => b'7',
    });
    Some((key, confidence))
}

fn fit(points: &[Point], threshold: f64) -> Result<(Vec<Vector>, Option<Vector>), &'static str> {
    if points.len() > MAX_SAMPLES {
        return Err("轨迹过长，请缩短手势");
    }
    if points.len() < 2 {
        return Err("轨迹太短，请画长一些");
    }
    let mut legs = segments(points, threshold).ok_or("转折过多，请简化手势")?;
    let tail = split_tail(points, &mut legs, threshold);
    if legs.is_empty() {
        return Err("轨迹太短，请画长一些");
    }
    Ok((legs, tail))
}

/// Learn a keypad sequence without snapping the drawing to an existing rule.
/// Discard unfinished turns instead of recording just the first arm of a V.
pub fn record_path(points: &[Point], threshold: u32) -> Option<String> {
    let pixels = pixel_threshold(threshold);
    let (legs, None) = fit(points, pixels).ok()? else {
        return None;
    };
    let legs = join_corners(legs);
    let mut key = String::new();
    if let Some((shape, confidence)) = chevron(&legs, pixels)
        && confidence >= 0.5
    {
        key.extend(shape.into_iter().map(char::from));
    } else {
        for leg in legs {
            let index = ((leg.angle() / 45.0).round() as i32).rem_euclid(8) as usize;
            let digit = char::from(DIRECTIONS[index]);
            if !key.ends_with(digit) {
                key.push(digit);
            }
        }
    }
    if key == "3" && started_refresh(points, pixels) {
        return None;
    }
    // On release, verify that the canonical rule accepts its own sample.
    // This rejects lossy encodings such as multiple kinks in one sector.
    recognize(points, threshold, [key.as_str()])?;
    Some(key)
}

/// Apply only to destructive actions, after ordinary recognition. An average
/// template score can hide a single bad turn or the start of another gesture.
pub fn precise_match(points: &[Point], threshold: u32, path: &str, score: u8) -> bool {
    if score < PRECISE_SCORE || !valid_key(path) {
        return false;
    }
    let threshold = pixel_threshold(threshold);
    let Ok((mut legs, None)) = fit(points, threshold) else {
        return false;
    };
    if legs.len() > path.len() {
        legs = join_corners(legs);
    }
    if legs.len() != path.len()
        || legs.iter().zip(path.bytes()).any(|(leg, digit)| {
            leg.length() < threshold.max(30.0)
                || separation(leg.angle() - sector(digit) as f64 * 45.0) > 15.0
        })
    {
        return false;
    }
    // The normal fitter may discard a short final hook. For a destructive
    // binding tolerate only a few pixels of drift at the end.
    let end = Vector::between(points[0], points[points.len() - 1]);
    let fitted = legs.iter().copied().fold(Vector::default(), Add::add);
    if (end - fitted).length() > (0.3 * threshold).clamp(3.0, 10.0) {
        return false;
    }
    if path == "3" && started_refresh(points, threshold) {
        return false;
    }
    if path.len() == 1 {
        let tolerance = (0.08 * end.length()).clamp(5.0, 16.0);
        return points.iter().all(|&p| {
            end.residual_squared(Vector::between(points[0], p)) <= tolerance * tolerance
        });
    }
    true
}

// Compare centered paths at 32 equal distances along the stroke. Each template
// uses the observed leg lengths, so we can sample the vector difference directly.
fn score(legs: &[Vector], key: &[u8], threshold: f64) -> f64 {
    if legs.is_empty() || legs.len() != key.len() {
        return 0.0;
    }
    let length: f64 = legs.iter().map(|leg| leg.length()).sum();
    let mut samples = [Vector::default(); 32];
    let mut index = 0;
    let mut offset = Vector::default();
    let (mut travelled, mut heading, mut turns, mut previous) = (0.0, 0.0, 0.0, None);
    for (leg, digit) in legs.iter().zip(key) {
        let angle = sector(*digit) as f64 * 45.0;
        let error = leg.angle() - angle;
        heading += separation(error);
        if let Some(prev) = previous {
            turns += separation(error - prev);
        }
        previous = Some(error);
        let (sin, cos) = angle.to_radians().sin_cos();
        let fraction = leg.length() / length;
        let delta = *leg * (1.0 / length) - Vector(cos, sin) * fraction;
        while index < samples.len() {
            let distance = index as f64 / (samples.len() - 1) as f64 - travelled;
            if distance > fraction + 1e-10 {
                break;
            }
            samples[index] = offset + delta * (distance / fraction);
            index += 1;
        }
        offset = offset + delta;
        travelled += fraction;
    }
    let n = samples.len() as f64;
    let center = samples.iter().copied().fold(Vector::default(), Add::add) * (1.0 / n);
    let drift = samples.iter().map(|p| (*p - center).length()).sum::<f64>() / n;
    let mut score = 100.0
        - 0.42 * heading / legs.len() as f64
        - 0.08 * turns / (legs.len() - 1).max(1) as f64
        - 18.0 * drift;
    if let Some((shape, confidence)) = chevron(legs, threshold) {
        if shape == key {
            score += (100.0 - score) * 0.96 * confidence;
        } else {
            score -= 20.0 * confidence;
        }
    }
    score
}

fn rank<'a>(
    points: &[Point],
    threshold: u32,
    bindings: impl Iterator<Item = &'a str>,
) -> Result<(&'a str, u8), (&'static str, u8)> {
    let threshold = pixel_threshold(threshold);
    let (legs, tail) = fit(points, threshold).map_err(|reason| (reason, 0))?;
    let rounded = join_corners(legs.clone());
    let mut paths = vec![(legs, 0.0)];
    if rounded.len() != paths[0].0.len() {
        paths.push((rounded, 4.0));
    }
    let mut seen = std::collections::HashSet::new();
    let (mut best, mut next, mut winner) = (0.0, 0.0_f64, None);
    let mut unfinished = false;
    let mut same_length = false;
    for (i, key) in bindings.enumerate() {
        if i >= 256 {
            return Err(("候选规则过多", 0));
        }
        if !valid_key(key) || !seen.insert(key) {
            continue;
        }
        let mut value = 0.0_f64;
        for (path, penalty) in &mut paths {
            if let Some(tail) = tail
                && key.len() > path.len()
            {
                path.push(tail);
                unfinished |=
                    score(path, &key.as_bytes()[..path.len()], threshold) >= MIN_SCORE - 8.0;
                path.pop();
            }
            same_length |= path.len() == key.len();
            value = value.max(score(path, key.as_bytes(), threshold) - *penalty);
        }
        if value > best {
            next = best;
            best = value;
            winner = Some(key);
        } else {
            next = next.max(value);
        }
    }
    let similarity = best.round() as u8;
    if seen.is_empty() {
        return Err(("没有适用的手势规则", 0));
    }
    if winner == Some("3") && seen.contains("39") && started_refresh(points, threshold) {
        return Err(("右上回折未完成", similarity));
    }
    if unfinished {
        return Err(("转折未完成，请再画长一些", similarity));
    }
    if !same_length {
        return Err(("没有相同段数的规则", 0));
    }
    if best < MIN_SCORE {
        return Err(("与已有规则的相似度不足", similarity));
    }
    if best - next < MIN_LEAD {
        return Err(("多条规则得分过于接近", similarity));
    }
    Ok((winner.unwrap(), similarity))
}

/// Bindings include explicit no-op overrides, which participate in ranking.
pub fn recognize<'a>(
    points: &[Point],
    threshold: u32,
    bindings: impl IntoIterator<Item = &'a str>,
) -> Option<&'a str> {
    rank(points, threshold, bindings.into_iter())
        .ok()
        .map(|(key, _)| key)
}

pub fn analyze<'a>(
    points: &[Point],
    threshold: u32,
    paths: impl Iterator<Item = &'a str>,
) -> Analysis {
    match rank(points, threshold, paths) {
        Ok((key, score)) => Analysis {
            path: Some(key.to_owned()),
            score,
            reason: "已匹配",
        },
        Err((reason, score)) => Analysis {
            path: None,
            score,
            reason,
        },
    }
}

#[cfg(test)]
mod tests;
