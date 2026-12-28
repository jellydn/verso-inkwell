//! A saved highlight's fill as one shape with rounded corners, as the phone
//! draws it: outer corners are cut and inner ones, where a line is wider than
//! the next, filled in. Everything but the corners is filled by the plain row
//! loops; the pixels at the corners are worked out from the page before that,
//! so each is tinted once.

use super::{Canvas, Pixels, Tint};
use crate::annotations::paint_union;
use crate::geom::Rect;

/// A corner of the outline at (`x`, `y`). It shapes the `size` pixels square
/// that lies `right` or left of it and `down` or up.
struct Corner {
    x: i32,
    y: i32,
    right: bool,
    down: bool,
    size: i32,
    /// The square is inside the shape, and loses its corner; else it is
    /// outside and gets one filled in.
    outer: bool,
}

/// Bands of the same height side by side, as `paint_union` cuts them.
type Strip = [Rect];

fn covers(strip: &Strip, x: i32) -> bool {
    strip.iter().any(|r| (r.x..r.right()).contains(&x))
}

/// The corners of the shape `bands` (from `paint_union`) make up, with squares
/// up to `radius`. A square takes at most half of the edges it lies on and ends
/// before any other part of the outline, so no two share a pixel.
fn corners(bands: &[Rect], radius: i32) -> Vec<Corner> {
    let strips: Vec<&Strip> = bands.chunk_by(|a, b| a.y == b.y).collect();
    let mut corners = Vec::new();
    if strips.is_empty() || radius <= 0 {
        return corners;
    }
    let mut add = |above: Option<usize>, below: Option<usize>| {
        let rows = [above, below].map(|at| at.map_or(&[][..], |at| strips[at]));
        let y = below.map_or_else(|| rows[0][0].bottom(), |at| strips[at][0].y);
        let mut ends: Vec<i32> = rows.iter().flat_map(|row| row.iter().flat_map(|r| [r.x, r.right()])).collect();
        ends.sort_unstable();
        ends.dedup();
        for (k, &x) in ends.iter().enumerate() {
            let filled = rows.map(|row| [covers(row, x - 1), covers(row, x)]);
            for (down, right) in [(false, false), (false, true), (true, false), (true, true)] {
                let (v, h) = (usize::from(down), usize::from(right));
                let outer = filled[v][h];
                let beside = [filled[v][1 - h], filled[1 - v][h]];
                let corner = if outer { beside == [false; 2] } else { beside == [true; 2] && filled[1 - v][1 - h] };
                let next = if right { ends.get(k + 1) } else { k.checked_sub(1).map(|k| &ends[k]) };
                let (true, Some(next), Some(at)) = (corner, next, if down { below } else { above }) else { continue };
                let size = radius.min((next - x).abs() / 2);
                let size = square(&strips, at, (x, right, down), filled[v], size);
                if size > 0 {
                    corners.push(Corner { x, y, right, down, size, outer });
                }
            }
        }
    };
    for at in 0..=strips.len() {
        let above = at.checked_sub(1);
        let below = (at < strips.len()).then_some(at);
        match (above, below) {
            (Some(a), Some(b)) if strips[a][0].bottom() != strips[b][0].y => {
                add(above, None);
                add(None, below);
            }
            _ => add(above, below),
        }
    }
    corners
}

/// `size`, or as much of it as fits along the outline's vertical edge at `x`,
/// which starts in strip `at` with `sides` filled left and right of it, and in
/// front of what else starts or ends beside that edge.
fn square(
    strips: &[&Strip],
    mut at: usize,
    (x, right, down): (i32, bool, bool),
    sides: [bool; 2],
    mut size: i32,
) -> i32 {
    let mut length = 0;
    while length < 2 * size {
        let strip = strips[at];
        let beyond = strip.iter().flat_map(|r| [r.x, r.right()]).filter(|&end| if right { end > x } else { end < x });
        if let Some(room) = beyond.map(|end| (end - x).abs()).min() {
            size = size.min(room.max(length));
        }
        length += strip[0].h;
        let next = if down { Some(at + 1) } else { at.checked_sub(1) };
        let Some((next, beside)) = next.and_then(|next| Some((next, *strips.get(next)?))) else { break };
        let touching = if down { strip[0].bottom() == beside[0].y } else { beside[0].bottom() == strip[0].y };
        if !touching || [covers(beside, x - 1), covers(beside, x)] != sides {
            break;
        }
        at = next;
    }
    size.min(length / 2)
}

impl Canvas {
    /// A saved highlight's fill over all of `rects`, which may overlap, with
    /// corners of `radius` pixels. `on_dark` as `highlight_rect_on_dark`. A gray
    /// canvas, which no phone has, gets square corners.
    pub fn highlight_shape(&mut self, rects: impl Iterator<Item = Rect>, radius: f32, tint: Tint, on_dark: bool) {
        let bounds = self.bounds();
        let bands = paint_union(rects.filter_map(|r| r.intersect(&bounds)));
        let color = if on_dark { tint.dark_shades().0 } else { tint.shades(self.dark).0 };
        let width = self.width as usize;
        let mut rounded: Vec<(usize, [u8; 4])> = Vec::new();
        if let Pixels::Rgba(pixels) = &self.pixels {
            let page = pixels.as_chunks::<4>().0;
            for corner in corners(&bands, radius.max(0.0).ceil() as i32) {
                let radius = radius.min(corner.size as f32);
                for down in 0..corner.size {
                    for along in 0..corner.size {
                        // From the circle's centre to the pixel's; past it the pixel is whole.
                        let [dx, dy] = [along, down].map(|d| (radius - d as f32 - 0.5).max(0.0));
                        let inside = (radius - dx.hypot(dy) + 0.5).clamp(0.0, 1.0);
                        let cover = ((if corner.outer { inside } else { 1.0 - inside }) * 255.0).round() as u32;
                        let x = if corner.right { corner.x + along } else { corner.x - 1 - along };
                        let y = if corner.down { corner.y + down } else { corner.y - 1 - down };
                        let at = y as usize * width + x as usize;
                        let [r, g, b, _] = page[at];
                        let blend = |v: u8, tint: u8| {
                            let tinted = if on_dark { v.max(tint) } else { v.min(tint) };
                            ((u32::from(v) * (255 - cover) + u32::from(tinted) * cover + 127) / 255) as u8
                        };
                        rounded.push((at, [blend(r, color.r), blend(g, color.g), blend(b, color.b), 255]));
                    }
                }
            }
        }
        for band in bands {
            if on_dark {
                self.highlight_rect_on_dark(band, tint);
            } else {
                self.highlight_rect(band, tint);
            }
        }
        if let Pixels::Rgba(pixels) = &mut self.pixels {
            let page = pixels.as_chunks_mut::<4>().0;
            for (at, pixel) in rounded {
                page[at] = pixel;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::Point;
    use crate::gfx::ColorMode;
    use crate::gfx::canvas::BLUE;

    /// A line of text on light paper, or on dark, under the shape of `rects`.
    fn drawn(rects: &[Rect], radius: f32, on_dark: bool) -> (Vec<[u8; 4]>, Vec<[u8; 4]>) {
        let mut canvas = Canvas::with_mode(100, 80, ColorMode::Color32);
        canvas.fill(if on_dark { 0 } else { 255 });
        canvas.fill_rect(Rect::new(0, 38, 100, 4), if on_dark { 255 } else { 0 });
        let before = canvas.raw().as_chunks::<4>().0.to_vec();
        canvas.highlight_shape(rects.iter().copied(), radius, BLUE, on_dark);
        (before, canvas.raw().as_chunks::<4>().0.to_vec())
    }

    #[test]
    fn lines_make_one_shape_with_rounded_outer_and_inner_corners() {
        let lines = [Rect::new(10, 10, 60, 20), Rect::new(10, 30, 30, 20)];
        for on_dark in [false, true] {
            let (page, shape) = drawn(&lines, 6.0, on_dark);
            let (_, square) = drawn(&lines, 0.0, on_dark);
            let full = if on_dark { BLUE.dark_shades().0 } else { BLUE.shades(false).0 }.rgba();
            let at = |x: usize, y: usize| shape[y * 100 + x];
            let paper = page[0];
            for (x, y) in [(10, 10), (69, 10), (69, 29), (10, 49), (39, 49)] {
                assert_eq!(at(x, y), paper, "the outer corner at {x},{y} is cut");
            }
            assert_eq!((at(40, 30), at(45, 35)), (full, paper), "the inner corner is filled in");
            let soft = at(11, 11);
            assert!((0..3).any(|c| soft[c] != paper[c] && soft[c] != full[c]), "{soft:?} is between");
            // Away from the corners the shape is the squares', letters too.
            for y in 0..80 {
                for x in 0..100 {
                    let near = [(10, 10), (70, 10), (70, 30), (40, 30), (10, 50), (40, 50)]
                        .iter()
                        .any(|&(cx, cy): &(i32, i32)| (x - cx).abs() <= 6 && (y - cy).abs() <= 6);
                    let i = (y * 100 + x) as usize;
                    assert!(near || shape[i] == square[i], "{x},{y}");
                }
            }
            // Line boxes that overlap by a few pixels look the same.
            let overlapping = [lines[0], Rect::new(10, 27, 30, 23)];
            assert!(drawn(&overlapping, 6.0, on_dark).1 == shape);
        }
    }

    #[test]
    fn corners_of_any_shape_keep_to_their_own_pixels() {
        let mut seed = 7_u32;
        let mut random = |below: i32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) as i32 % below
        };
        for round in 0..2000 {
            let rects: Vec<Rect> =
                (0..2 + round % 5).map(|_| Rect::new(random(40), random(40), 1 + random(30), 1 + random(24))).collect();
            let mut taken = std::collections::HashSet::new();
            for c in corners(&paint_union(rects.iter().copied()), 8) {
                for i in 0..c.size * c.size {
                    let (along, down) = (i % c.size, i / c.size);
                    let x = if c.right { c.x + along } else { c.x - 1 - along };
                    let y = if c.down { c.y + down } else { c.y - 1 - down };
                    assert!(taken.insert((x, y)), "two corners at {x},{y} of {rects:?}");
                    let inside = rects.iter().any(|r| r.contains(Point::new(x, y)));
                    assert_eq!(inside, c.outer, "{x},{y} of {rects:?}");
                }
            }
        }
    }
}
