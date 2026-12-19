//! Squarified treemap layout (Bruls, Huizing & van Wijk). Produces tiles in
//! relative coordinates (0..1) for a container with the given aspect ratio.

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// Lays out `sizes` (must be sorted descending; zeros are ignored) inside a
/// `width` × `height` area. Returns one rect per input, in input order,
/// expressed relative to the area (0..1). Zero-size inputs get empty rects.
pub fn squarify(sizes: &[f64], width: f64, height: f64) -> Vec<Rect> {
    let mut out = vec![Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 }; sizes.len()];
    let total: f64 = sizes.iter().filter(|s| **s > 0.0).sum();
    if total <= 0.0 || width <= 0.0 || height <= 0.0 {
        return out;
    }
    let scale = width * height / total;
    let areas: Vec<f64> = sizes.iter().map(|s| s.max(0.0) * scale).collect();
    let (mut x, mut y, mut w, mut h) = (0.0, 0.0, width, height);
    let mut i = 0;
    while i < areas.len() && areas[i] > 0.0 {
        let side = w.min(h);
        // Grow the row while it improves the worst aspect ratio.
        let mut end = i + 1;
        let mut row_sum = areas[i];
        let mut best = worst(&areas[i..end], row_sum, side);
        while end < areas.len() && areas[end] > 0.0 {
            let next_sum = row_sum + areas[end];
            let next_worst = worst(&areas[i..=end], next_sum, side);
            if next_worst > best {
                break;
            }
            best = next_worst;
            row_sum = next_sum;
            end += 1;
        }
        // Lay out the row along the shorter side.
        let thickness = row_sum / side;
        let mut offset = 0.0;
        for k in i..end {
            let len = areas[k] / thickness;
            out[k] = if w >= h {
                Rect { x, y: y + offset, w: thickness, h: len }
            } else {
                Rect { x: x + offset, y, w: len, h: thickness }
            };
            offset += len;
        }
        if w >= h {
            x += thickness;
            w -= thickness;
        } else {
            y += thickness;
            h -= thickness;
        }
        i = end;
    }
    for r in &mut out {
        r.x /= width;
        r.w /= width;
        r.y /= height;
        r.h /= height;
    }
    out
}

fn worst(row: &[f64], sum: f64, side: f64) -> f64 {
    let max = row.iter().cloned().fold(f64::MIN, f64::max);
    let min = row.iter().cloned().fold(f64::MAX, f64::min);
    let s2 = side * side;
    let sum2 = sum * sum;
    (s2 * max / sum2).max(sum2 / (s2 * min))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn areas_are_proportional_and_disjoint() {
        let sizes = [60.0, 30.0, 20.0, 10.0, 5.0, 3.0, 1.0];
        let rects = squarify(&sizes, 800.0, 500.0);
        let total: f64 = sizes.iter().sum();
        for (s, r) in sizes.iter().zip(&rects) {
            let area = r.w * r.h;
            assert!((area - s / total).abs() < 1e-9, "area {area} vs {}", s / total);
            assert!(r.x >= -1e-9 && r.y >= -1e-9 && r.x + r.w <= 1.0 + 1e-9 && r.y + r.h <= 1.0 + 1e-9);
        }
        for i in 0..rects.len() {
            for j in i + 1..rects.len() {
                let (a, b) = (rects[i], rects[j]);
                let overlap_w = (a.x + a.w).min(b.x + b.w) - a.x.max(b.x);
                let overlap_h = (a.y + a.h).min(b.y + b.h) - a.y.max(b.y);
                assert!(overlap_w <= 1e-9 || overlap_h <= 1e-9, "tiles {i} and {j} overlap");
            }
        }
    }

    #[test]
    fn handles_degenerate_input() {
        assert!(squarify(&[], 10.0, 10.0).is_empty());
        let r = squarify(&[0.0, 0.0], 10.0, 10.0);
        assert_eq!(r[0].w, 0.0);
        let r = squarify(&[5.0], 10.0, 10.0);
        assert!((r[0].w - 1.0).abs() < 1e-9 && (r[0].h - 1.0).abs() < 1e-9);
    }
}
