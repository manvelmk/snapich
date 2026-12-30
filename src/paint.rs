//! Turns a document into pixels. Letters come from outside, as only Windows can draw its fonts.

use crate::doc::*;

/// How much of each pixel a letter covers, 0 to 255.
pub struct Mask {
    pub w: i32,
    pub h: i32,
    pub cover: Vec<u8>,
}

/// A top-down 0x00RRGGBB picture to paint on.
pub struct Canvas<'a> {
    pub px: &'a mut [u32],
    pub w: i32,
    pub h: i32,
}

/// Turns the original picture the way the document says.
pub fn turned(source: &[u32], doc: &Doc) -> Vec<u32> {
    let (sw, sh) = (doc.source.0 as usize, doc.source.1 as usize);
    let (w, h) = (doc.size().0 as usize, doc.size().1 as usize);
    let mut out = Vec::with_capacity(w * h);
    for y in 0..h {
        for x in 0..w {
            let (sx, sy) = match doc.quarters {
                0 => (x, y),
                1 => (y, sh - 1 - x),
                2 => (sw - 1 - x, sh - 1 - y),
                _ => (sw - 1 - y, x),
            };
            out.push(source[sy * sw + if doc.flipped { sw - 1 - sx } else { sx }]);
        }
    }
    out
}

/// Paints the visible layers over the turned picture that is already on the canvas.
pub fn layers(doc: &Doc, c: &mut Canvas, letters: &dyn Fn(&Layer) -> Mask) {
    for l in doc.layers.iter().filter(|l| !l.hidden) {
        layer(l, c, letters);
    }
}

fn layer(l: &Layer, c: &mut Canvas, letters: &dyn Fn(&Layer) -> Mask) {
    let a = l.area();
    let half = l.size / 2.0;
    match l.kind {
        Kind::Text => {
            if l.filled {
                c.shape(a, contrast(l.color), |p| box_distance(p, a));
            }
            c.letters(&letters(l), a.left.round() as i32, a.top.round() as i32, l.color);
        }
        Kind::Number => {
            c.shape(a, l.color, |p| distance(p, a.center()) - a.width().min(a.height()) / 2.0);
            let m = letters(l);
            let (x, y) = a.center();
            let (x, y) = (x - m.w as f32 / 2.0, y - m.h as f32 / 2.0);
            c.letters(&m, x.round() as i32, y.round() as i32, contrast(l.color));
        }
        Kind::Line => path(c, &l.points, l.size, l.color),
        Kind::Pen => path(c, &l.points, l.size, l.color),
        Kind::Arrow => arrow(c, l),
        Kind::Box if l.filled => c.shape(a, l.color, |p| box_distance(p, a)),
        Kind::Box => c.shape(a.grow(half), l.color, |p| {
            box_distance(p, a.grow(half)).max(-box_distance(p, a.grow(-half)))
        }),
        Kind::Ellipse if l.filled => c.shape(a, l.color, |p| ellipse_distance(p, a)),
        Kind::Ellipse => c.shape(a.grow(half), l.color, |p| ellipse_distance(p, a).abs() - half),
        Kind::Highlight => c.each(a, |px| {
            // Like a real marker: light things take its colour, dark things stay dark.
            let part = |shift: u32| (*px >> shift & 255) * (l.color >> shift & 255) / 255 << shift;
            *px = part(16) | part(8) | part(0);
        }),
        Kind::Blur => blur(c, a, l.size),
    }
}

/// Black or white, whichever can be read on this colour.
pub fn contrast(color: u32) -> u32 {
    let light = (color >> 16 & 255) * 299 + (color >> 8 & 255) * 587 + (color & 255) * 114;
    if light > 150_000 { 0 } else { 0xff_ffff }
}

/// Distance to a box with sharp corners; negative inside.
fn box_distance(p: Point, a: Area) -> f32 {
    (a.left - p.0).max(p.0 - a.right).max(a.top - p.1).max(p.1 - a.bottom)
}

fn arrow(c: &mut Canvas, l: &Layer) {
    let (from, tip) = (l.points[0], l.points[1]);
    let length = distance(from, tip);
    if length < 1.0 {
        return;
    }
    let along = ((tip.0 - from.0) / length, (tip.1 - from.1) / length);
    let head = (l.size * 4.0 + 6.0).min(length);
    let wide = head * 0.5;
    let at = |back: f32, side: f32| {
        (tip.0 - along.0 * back - along.1 * side, tip.1 - along.1 * back + along.0 * side)
    };
    let (left, right) = (at(head, wide), at(head, -wide));
    let neck = at(head * 0.9, 0.0);
    // One shape, so that the shaft and the head join without a seam.
    c.shape(Area::around(&[from, tip, left, right]).grow(l.size), l.color, |p| {
        let shaft = distance_to_line(p, from, neck) - l.size / 2.0;
        shaft.min(triangle_distance(p, tip, left, right))
    });
}

fn triangle_distance(p: Point, a: Point, b: Point, c: Point) -> f32 {
    let edge = distance_to_line(p, a, b).min(distance_to_line(p, b, c)).min(distance_to_line(p, c, a));
    let side = |a: Point, b: Point| (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0);
    let (x, y, z) = (side(a, b), side(b, c), side(c, a));
    let inside = x >= 0.0 && y >= 0.0 && z >= 0.0 || x <= 0.0 && y <= 0.0 && z <= 0.0;
    if inside { -edge } else { edge }
}

/// A round brush along a path.
fn path(c: &mut Canvas, points: &[Point], size: f32, color: u32) {
    let Some((left, top, right, bottom)) = c.span(Area::around(points).grow(size / 2.0 + 1.0)) else { return };
    // Collected first, so that where the path crosses itself the edges do not add up.
    let w = (right - left) as usize;
    let mut cover = vec![0u8; w * (bottom - top) as usize];
    let single = [points[0], points[0]];
    let lines = if points.len() == 1 { single.windows(2) } else { points.windows(2) };
    for line in lines {
        let Some((l, t, r, b)) = c.span(Area::around(line).grow(size / 2.0 + 1.0)) else { continue };
        for y in t..b {
            for x in l..r {
                let d = distance_to_line((x as f32 + 0.5, y as f32 + 0.5), line[0], line[1]) - size / 2.0;
                let v = ((0.5 - d).clamp(0.0, 1.0) * 255.0) as u8;
                let at = &mut cover[(y - top) as usize * w + (x - left) as usize];
                *at = (*at).max(v);
            }
        }
    }
    c.letters(&Mask { w: right - left, h: bottom - top, cover }, left, top, color);
}

/// Blurs an area so that it can't be made readable again: blocks of pixels are first replaced
/// by their average, which really discards the detail, and then smoothed.
fn blur(c: &mut Canvas, a: Area, strength: f32) {
    let Some((left, top, right, bottom)) = c.span(a) else { return };
    let (w, h, stride) = ((right - left) as usize, (bottom - top) as usize, c.w as usize);
    let block = (strength.round() as usize).max(2);
    let at = |x: usize, y: usize| (top as usize + y) * stride + left as usize + x;
    let mut part: Vec<[u32; 3]> = Vec::with_capacity(w * h);
    for y in 0..h {
        part.extend((0..w).map(|x| {
            let p = c.px[at(x, y)];
            [p >> 16 & 255, p >> 8 & 255, p & 255]
        }));
    }
    for by in (0..h).step_by(block) {
        for bx in (0..w).step_by(block) {
            let (ex, ey) = ((bx + block).min(w), (by + block).min(h));
            let mut sum = [0u32; 3];
            for y in by..ey {
                for p in &part[y * w + bx..y * w + ex] {
                    (0..3).for_each(|i| sum[i] += p[i]);
                }
            }
            let average = sum.map(|s| s / ((ex - bx) * (ey - by)) as u32);
            for y in by..ey {
                part[y * w + bx..y * w + ex].fill(average);
            }
        }
    }
    let radius = block / 2 + 1;
    for _ in 0..2 {
        // Smoothing rows and swapping rows with columns, twice, does both directions.
        let turned = smooth_rows(&part, w, h, radius);
        part = smooth_rows(&turned, h, w, radius);
    }
    for y in 0..h {
        for x in 0..w {
            let [r, g, b] = part[y * w + x];
            c.px[at(x, y)] = r << 16 | g << 8 | b;
        }
    }
}

/// Averages each pixel with its neighbours in the row. The result has rows and columns swapped.
fn smooth_rows(src: &[[u32; 3]], w: usize, h: usize, radius: usize) -> Vec<[u32; 3]> {
    let mut out = vec![[0; 3]; src.len()];
    let count = (2 * radius + 1) as u32;
    for (y, row) in src.chunks(w).enumerate() {
        let pixel = |x: isize| row[x.clamp(0, w as isize - 1) as usize];
        let r = radius as isize;
        let mut sum = [0u32; 3];
        (-r..=r).for_each(|x| (0..3).for_each(|i| sum[i] += pixel(x)[i]));
        for x in 0..w as isize {
            out[x as usize * h + y] = sum.map(|s| (s + count / 2) / count);
            (0..3).for_each(|i| sum[i] = sum[i] + pixel(x + r + 1)[i] - pixel(x - r)[i]);
        }
    }
    out
}

impl Canvas<'_> {
    /// The whole pixels an area touches, or None if that is nothing.
    fn span(&self, a: Area) -> Option<(i32, i32, i32, i32)> {
        let left = (a.left.floor() as i32).max(0);
        let top = (a.top.floor() as i32).max(0);
        let right = (a.right.ceil() as i32).min(self.w);
        let bottom = (a.bottom.ceil() as i32).min(self.h);
        (left < right && top < bottom).then_some((left, top, right, bottom))
    }

    fn each(&mut self, a: Area, f: impl Fn(&mut u32)) {
        let Some((left, top, right, bottom)) = self.span(a) else { return };
        for y in top..bottom {
            let row = y as usize * self.w as usize;
            self.px[row + left as usize..row + right as usize].iter_mut().for_each(&f);
        }
    }

    /// Fills where `outside` is negative, with smooth edges.
    fn shape(&mut self, a: Area, color: u32, outside: impl Fn(Point) -> f32) {
        let Some((left, top, right, bottom)) = self.span(a.grow(1.0)) else { return };
        for y in top..bottom {
            for x in left..right {
                let cover = 0.5 - outside((x as f32 + 0.5, y as f32 + 0.5));
                if cover > 0.0 {
                    let px = &mut self.px[y as usize * self.w as usize + x as usize];
                    *px = mix(*px, color, (cover.min(1.0) * 255.0) as u32);
                }
            }
        }
    }

    fn letters(&mut self, m: &Mask, left: i32, top: i32, color: u32) {
        for y in 0..m.h {
            for x in 0..m.w {
                let (cx, cy) = (left + x, top + y);
                let cover = m.cover[(y * m.w + x) as usize];
                if cover > 0 && cx >= 0 && cy >= 0 && cx < self.w && cy < self.h {
                    let px = &mut self.px[(cy * self.w + cx) as usize];
                    *px = mix(*px, color, cover as u32);
                }
            }
        }
    }
}

fn mix(under: u32, over: u32, cover: u32) -> u32 {
    let part = |shift: u32| {
        let (u, o) = (under >> shift & 255, over >> shift & 255);
        (u * (255 - cover) + o * cover + 127) / 255 << shift
    };
    part(16) | part(8) | part(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::tests::layer;

    const W: i32 = 60;
    const H: i32 = 40;

    fn paint(l: Vec<Layer>, back: u32) -> Vec<u32> {
        let mut px = vec![back; (W * H) as usize];
        let mut d = Doc::new(W, H);
        d.layers = l;
        let letters = |_: &Layer| Mask { w: 2, h: 2, cover: vec![255; 4] };
        layers(&d, &mut Canvas { px: &mut px, w: W, h: H }, &letters);
        px
    }
    fn at(px: &[u32], x: i32, y: i32) -> u32 {
        px[(y * W + x) as usize]
    }

    #[test]
    fn turning_moves_pixels_like_layers() {
        // A single bright pixel and a layer around it have to stay together.
        let (w, h) = (7, 4);
        let mut source = vec![0; 28];
        source[(w + 2) as usize] = 9; // at 2, 1
        let mut d = Doc::new(w, h);
        d.layers.push(layer(Kind::Box, (2.0, 1.0), (3.0, 2.0)));
        for t in [Turn::Right, Turn::FlipSideways, Turn::Right, Turn::FlipUpDown, Turn::Left, Turn::Left, Turn::FlipSideways, Turn::Left] {
            d.turn(t);
            let px = turned(&source, &d);
            let i = px.iter().position(|p| *p == 9).unwrap() as i32;
            let a = d.layers[0].area();
            assert_eq!((i % d.size().0, i / d.size().0), (a.left as i32, a.top as i32), "{t:?}");
        }
    }

    #[test]
    fn shapes_cover_what_they_should() {
        let px = paint(vec![layer(Kind::Box, (10.0, 10.0), (30.0, 30.0))], 0xffffff);
        assert_eq!([at(&px, 10, 20), at(&px, 8, 8), at(&px, 20, 20), at(&px, 7, 20)], [0xff0000, 0xff0000, 0xffffff, 0xffffff]);
        let mut e = layer(Kind::Ellipse, (10.0, 10.0), (30.0, 30.0));
        e.filled = true;
        let px = paint(vec![e], 0xffffff);
        assert_eq!([at(&px, 20, 20), at(&px, 11, 11), at(&px, 20, 11)], [0xff0000, 0xffffff, 0xff0000]);
        let px = paint(vec![layer(Kind::Arrow, (5.0, 20.0), (50.0, 20.0))], 0xffffff);
        assert_eq!([at(&px, 10, 20), at(&px, 47, 20), at(&px, 31, 13), at(&px, 10, 13)], [0xff0000, 0xff0000, 0xff0000, 0xffffff]);
        let mut dot = layer(Kind::Pen, (20.0, 20.0), (20.0, 20.0));
        dot.points.pop();
        assert_eq!(at(&paint(vec![dot], 0), 20, 20), 0xff0000);
    }

    #[test]
    fn highlight_keeps_dark_text_dark() {
        let mut l = layer(Kind::Highlight, (0.0, 0.0), (30.0, 40.0));
        l.color = 0xffff00;
        assert_eq!(at(&paint(vec![l.clone()], 0xffffff), 5, 5), 0xffff00);
        assert_eq!(at(&paint(vec![l.clone()], 0x101010), 5, 5), 0x101000);
        assert_eq!(at(&paint(vec![l], 0xffffff), 35, 5), 0xffffff);
    }

    #[test]
    fn blur_removes_detail_and_stays_inside() {
        let mut px: Vec<u32> = (0..W * H).map(|i| if (i % W + i / W) % 2 == 0 { 0xffffff } else { 0 }).collect();
        let before = px.clone();
        let mut l = layer(Kind::Blur, (10.0, 10.0), (40.0, 30.0));
        l.size = 8.0;
        let mut d = Doc::new(W, H);
        d.layers.push(l);
        layers(&d, &mut Canvas { px: &mut px, w: W, h: H }, &|_| unreachable!());
        for y in 0..H {
            for x in 0..W {
                let v = at(&px, x, y);
                if (10..40).contains(&x) && (10..30).contains(&y) {
                    assert!((0x70..0x90).contains(&(v & 255)), "{x},{y}: {v:06x}");
                } else {
                    assert_eq!(v, at(&before, x, y));
                }
            }
        }
    }

    #[test]
    fn layers_outside_the_picture_do_no_harm() {
        for (kind, _) in KINDS {
            for (a, b) in [((-50.0, -50.0), (-10.0, -10.0)), ((-20.0, -20.0), (200.0, 200.0)), ((5.0, 5.0), (5.0, 5.0)), ((90.0, 9.0), (70.0, 5.0))] {
                paint(vec![layer(kind, a, b)], 0);
            }
        }
    }

    #[test]
    fn later_layers_are_on_top_and_hidden_ones_are_gone() {
        let mut a = layer(Kind::Box, (0.0, 0.0), (20.0, 20.0));
        let mut b = a.clone();
        (a.filled, b.filled, b.color) = (true, true, 0x00ff00);
        assert_eq!(at(&paint(vec![a.clone(), b.clone()], 0), 9, 9), 0x00ff00);
        b.hidden = true;
        assert_eq!(at(&paint(vec![a, b], 0), 9, 9), 0xff0000);
    }
}
