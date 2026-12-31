//! Where the webcam goes in a recording, and its picture in that size and shape.

use crate::pixels::Rect;

/// A picture from the camera as 0x..RRGGBB.
pub struct Picture {
    pub pixels: Vec<u32>,
    pub w: i32,
    pub h: i32,
}

/// Remembered from one recording to the next, whatever their size. In thousandths.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    /// From the left and top edge of the recorded area to the right and bottom one.
    pub x: i32,
    pub y: i32,
    /// The height, compared to the shorter side of the area.
    pub size: i32,
    /// A circle, or the whole picture of the camera.
    pub round: bool,
}

impl Default for Place {
    fn default() -> Place {
        Place { x: 1000, y: 1000, size: 260, round: true }
    }
}

const SMALLEST: i32 = 64;
/// A webcam can be nearer to the edge than the usual margin.
const PLACES: std::ops::RangeInclusive<i32> = -500..=1500;

impl Place {
    pub fn parse(text: &str) -> Option<Place> {
        let n: Vec<i32> = text.split(',').map(|n| n.trim().parse().ok()).collect::<Option<_>>()?;
        let &[x, y, size, round] = n.as_slice() else { return None };
        (PLACES.contains(&x) && PLACES.contains(&y) && (20..=1000).contains(&size)).then_some(Place { x, y, size, round: round != 0 })
    }

    pub fn to_text(self) -> String {
        format!("{},{},{},{}", self.x, self.y, self.size, self.round as u8)
    }

    /// Where the webcam goes on an area, for a camera with pictures of this size.
    pub fn rect(self, area: Rect, margin: i32, camera: (i32, i32)) -> Rect {
        let (w, h) = sized(area.width().min(area.height()) * self.size / 1000, self.round, camera);
        let start = |from: i32, room: i32, at: i32| {
            let free = room - 2 * margin;
            if free > 0 { from + margin + (free as f64 * at as f64 / 1000.0).round() as i32 } else { from + room / 2 }
        };
        let left = start(area.left, area.width() - w, self.x);
        let top = start(area.top, area.height() - h, self.y);
        Rect { left, top, right: left + w, bottom: top + h }
    }

    /// The opposite: what to remember about a webcam at `r`.
    pub fn of(r: Rect, area: Rect, margin: i32, round: bool) -> Place {
        let part = |from: i32, room: i32, at: i32| {
            let free = room - 2 * margin;
            if free > 0 { ((at - from - margin) as f64 * 1000.0 / free as f64).round().clamp(*PLACES.start() as f64, *PLACES.end() as f64) as i32 } else { 1000 }
        };
        let side = area.width().min(area.height()).max(1);
        Place {
            x: part(area.left, area.width() - r.width(), r.left),
            y: part(area.top, area.height() - r.height(), r.top),
            size: ((r.height() as f64 * 1000.0 / side as f64).round() as i32).clamp(20, 1000),
            round,
        }
    }
}

/// The width and height for a wanted height.
pub fn sized(height: i32, round: bool, camera: (i32, i32)) -> (i32, i32) {
    let h = height.max(SMALLEST);
    (if round { h } else { h * camera.0 / camera.1.max(1) }, h)
}

/// The same webcam in another size around the same middle.
pub fn resized(r: Rect, height: i32, round: bool, camera: (i32, i32)) -> Rect {
    let (w, h) = sized(height, round, camera);
    let (left, top) = ((r.left + r.right - w).div_euclid(2), (r.top + r.bottom - h).div_euclid(2));
    Rect { left, top, right: left + w, bottom: top + h }
}

/// Which of a camera's formats to use, given as width, height and pictures per second: fluent,
/// and about 720 lines, which is plenty for a corner of a video and quick to work with.
pub fn choose_format(formats: &[(u32, u32, u32)]) -> Option<usize> {
    (0..formats.len()).min_by_key(|i| {
        let (w, h, fps) = formats[*i];
        let wide = w * 9 == h * 16;
        (fps < 24, h.abs_diff(720) + if wide { 0 } else { 100 }, fps.abs_diff(30))
    })
}

/// The middle of a picture in another size, with a smooth round edge or slightly round corners.
/// The result has its transparency in the top byte and is ready for blending: colors are
/// already multiplied by it.
pub fn stamp(p: &Picture, w: i32, h: i32, round: bool) -> Vec<u32> {
    if p.w < 1 || p.h < 1 || w < 1 || h < 1 {
        return vec![0; (w.max(0) * h.max(0)) as usize];
    }
    // The largest part of the picture with the wanted shape.
    let scale = (p.w as f32 / w as f32).min(p.h as f32 / h as f32);
    let (left, top) = ((p.w as f32 - w as f32 * scale) / 2.0, (p.h as f32 - h as f32 * scale) / 2.0);
    let corner = if round { w.min(h) as f32 / 2.0 } else { w.min(h) as f32 / 16.0 };
    let color = |x: i32, y: i32| p.pixels[(y.clamp(0, p.h - 1) * p.w + x.clamp(0, p.w - 1)) as usize];
    let parts = |c: u32| [c >> 16 & 255, c >> 8 & 255, c & 255].map(|v| v as f32);
    let mut out = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        for x in 0..w {
            // The distance to the edge, along the round parts of it.
            let away = |at: i32, len: i32| ((at as f32 + 0.5 - len as f32 / 2.0).abs() - (len as f32 / 2.0 - corner)).max(0.0);
            let cover = (corner - away(x, w).hypot(away(y, h)) + 0.5).clamp(0.0, 1.0);
            if cover == 0.0 {
                out.push(0);
                continue;
            }
            let (from_x, from_y) = (left + x as f32 * scale, top + y as f32 * scale);
            let mut sum = [0f32; 3];
            if scale > 1.0 {
                // The average of everything that ends up in this pixel.
                let (x0, y0) = (from_x as i32, from_y as i32);
                let (x1, y1) = (((from_x + scale) as i32).max(x0 + 1), ((from_y + scale) as i32).max(y0 + 1));
                for (sx, sy) in (y0..y1).flat_map(|sy| (x0..x1).map(move |sx| (sx, sy))) {
                    parts(color(sx, sy)).iter().zip(&mut sum).for_each(|(c, s)| *s += c);
                }
                sum = sum.map(|s| s / ((x1 - x0) * (y1 - y0)) as f32);
            } else {
                // Between the four nearest pixels.
                let (cx, cy) = (from_x + scale / 2.0 - 0.5, from_y + scale / 2.0 - 0.5);
                let (x0, y0) = (cx.floor(), cy.floor());
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let near = |d: i32, f: f32| if d == 0 { 1.0 - f } else { f };
                    let share = near(dx, cx - x0) * near(dy, cy - y0);
                    parts(color(x0 as i32 + dx, y0 as i32 + dy)).iter().zip(&mut sum).for_each(|(c, s)| *s += c * share);
                }
            }
            let [r, g, b] = sum.map(|v| (v * cover).round() as u32);
            out.push(((cover * 255.0).round() as u32) << 24 | r << 16 | g << 8 | b);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect { left: 100, top: 50, right: 2020, bottom: 1130 };

    #[test]
    fn a_place_survives_the_way_there_and_back() {
        for place in [Place::default(), Place { x: 0, y: 0, size: 500, round: false }, Place { x: 333, y: 712, size: 180, round: false }] {
            let r = place.rect(AREA, 24, (1280, 720));
            assert_eq!(r.intersect(&AREA), r);
            let back = Place::of(r, AREA, 24, place.round);
            assert!((back.x - place.x).abs() <= 1 && (back.y - place.y).abs() <= 1 && (back.size - place.size).abs() <= 1, "{back:?}");
            assert_eq!(Place::parse(&place.to_text()), Some(place));
        }
        let r = Place::default().rect(AREA, 24, (1280, 720));
        assert_eq!((r.width(), r.height(), r.right, r.bottom), (280, 280, 2020 - 24, 1130 - 24));
        for bad in ["", "1,2,3", "1,2,3,x", "-501,0,300,1", "0,0,5000,1"] {
            assert_eq!(Place::parse(bad), None);
        }
    }

    #[test]
    fn a_tiny_area_or_one_left_behind_is_no_problem() {
        let tiny = Rect { left: 0, top: 0, right: 40, bottom: 30 };
        let r = Place::default().rect(tiny, 24, (640, 480));
        assert_eq!((r.width(), r.height()), (SMALLEST, SMALLEST));
        let away = Place::of(r.offset(-900, 5000), AREA, 24, true);
        assert_eq!((away.x, away.y), (-500, 1500));
        let corner = r.offset(AREA.right - r.right, AREA.top - r.top);
        assert_eq!(Place::of(corner, AREA, 24, true).rect(AREA, 24, (640, 480)), corner);
    }

    #[test]
    fn resizing_keeps_the_middle() {
        let r = resized(Rect { left: 0, top: 0, right: 200, bottom: 200 }, 100, false, (1280, 720));
        assert_eq!(r, Rect { left: 11, top: 50, right: 188, bottom: 150 });
    }

    #[test]
    fn formats_are_fluent_first() {
        assert_eq!(choose_format(&[(1920, 1080, 30), (1280, 720, 10), (1280, 720, 30), (640, 480, 30)]), Some(2));
        assert_eq!(choose_format(&[(1280, 720, 10), (640, 480, 30)]), Some(1));
        assert_eq!(choose_format(&[]), None);
    }

    #[test]
    fn stamps_are_cut_out_and_keep_their_colors() {
        let p = Picture { pixels: [vec![0xff0000; 8], vec![0x00ff00; 8]].concat().repeat(9), w: 16, h: 9 };
        for (w, h) in [(9, 9), (64, 64), (4, 4)] {
            let s = stamp(&p, w, h, true);
            let at = |x: i32, y: i32| s[(y * w + x) as usize];
            assert_eq!(at(0, 0) >> 24, if w == 4 { at(0, 0) >> 24 } else { 0 });
            assert_eq!(at(w / 4, h / 2), 0xffff0000);
            assert_eq!(at(w - 1 - w / 4, h / 2), 0xff00ff00);
            // No color is stronger than its transparency allows.
            assert!(s.iter().all(|c| [c >> 16 & 255, c >> 8 & 255, c & 255].iter().all(|v| *v <= c >> 24)));
        }
        let s = stamp(&p, 160, 90, false);
        assert_eq!((s[0] >> 24, s[80 * 160 / 2 + 3]), (0, 0xffff0000));
    }
}
