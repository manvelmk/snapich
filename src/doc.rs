//! What an edited image consists of: the original picture, how it is turned and cropped, and the
//! layers on top. Nothing here changes the picture itself, so everything can be undone later.
//!
//! Layers and the crop are in the coordinates of the picture as it is turned now.

pub type Point = (f32, f32);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Area {
    pub fn around(points: &[Point]) -> Area {
        let mut a = Area { left: f32::MAX, top: f32::MAX, right: f32::MIN, bottom: f32::MIN };
        for (x, y) in points {
            a = Area { left: a.left.min(*x), top: a.top.min(*y), right: a.right.max(*x), bottom: a.bottom.max(*y) };
        }
        a
    }
    pub fn width(&self) -> f32 {
        self.right - self.left
    }
    pub fn height(&self) -> f32 {
        self.bottom - self.top
    }
    pub fn center(&self) -> Point {
        ((self.left + self.right) / 2.0, (self.top + self.bottom) / 2.0)
    }
    /// From the top left one to the right and around.
    pub fn corners(&self) -> [Point; 4] {
        [(self.left, self.top), (self.right, self.top), (self.right, self.bottom), (self.left, self.bottom)]
    }
    pub fn grow(&self, by: f32) -> Area {
        Area { left: self.left - by, top: self.top - by, right: self.right + by, bottom: self.bottom + by }
    }
    pub fn contains(&self, p: Point) -> bool {
        p.0 >= self.left && p.0 <= self.right && p.1 >= self.top && p.1 <= self.bottom
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Arrow,
    Line,
    Box,
    Ellipse,
    Pen,
    Highlight,
    Blur,
    Number,
    Bubble,
}

pub const KINDS: [(Kind, &str); 10] = [
    (Kind::Text, "Text"),
    (Kind::Bubble, "Bubble"),
    (Kind::Arrow, "Arrow"),
    (Kind::Line, "Line"),
    (Kind::Box, "Box"),
    (Kind::Ellipse, "Ellipse"),
    (Kind::Pen, "Pen"),
    (Kind::Highlight, "Highlight"),
    (Kind::Blur, "Blur"),
    (Kind::Number, "Number"),
];

impl Kind {
    pub fn name(self) -> &'static str {
        KINDS.iter().find(|k| k.0 == self).unwrap().1
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub kind: Kind,
    /// The two ends of a line, two opposite corners, or the whole path of a pen.
    /// A text or number has its top left corner and its bottom right one, which follow its size.
    /// A bubble has those of its box, and then the tip of its tail.
    pub points: Vec<Point>,
    /// How far everything in `points` is turned around the middle of the layer, in radians to the
    /// right. Always 0 for lines, whose points turn themselves.
    pub angle: f32,
    /// What the layer turns around while it is dragged, in the picture. None is its middle.
    pub pivot: Option<Point>,
    /// 0xRRGGBB
    pub color: u32,
    /// Line thickness; the height of letters; the strength of a blur.
    pub size: f32,
    /// A filled shape, or text with a background.
    pub filled: bool,
    pub hidden: bool,
    pub text: String,
    pub font: String,
    pub bold: bool,
    pub italic: bool,
}

impl Layer {
    pub fn area(&self) -> Area {
        Area::around(if self.kind == Kind::Bubble { &self.points[..2] } else { &self.points })
    }
    /// Where a point of the layer is in the picture, once the layer is turned.
    pub fn to_picture(&self, p: Point) -> Point {
        rotate(p, self.area().center(), self.angle)
    }
    /// The opposite: where a point in the picture is for the layer as if it were not turned.
    pub fn to_layer(&self, p: Point) -> Point {
        rotate(p, self.area().center(), -self.angle)
    }
    pub fn tip(&self) -> Option<Point> {
        (self.kind == Kind::Bubble).then(|| self.to_picture(self.points[2]))
    }
    pub fn set_tip(&mut self, to: Point) {
        self.points[2] = self.to_layer(to);
    }
    pub fn pivot(&self) -> Point {
        self.pivot.unwrap_or(self.area().center())
    }
    /// Turns the layer around its pivot, which stays where it is.
    pub fn turn_by(&mut self, angle: f32) {
        let around = self.pivot();
        if self.is_line() {
            self.points.iter_mut().for_each(|p| *p = rotate(*p, around, angle));
            return;
        }
        let from = self.area().center();
        let to = rotate(from, around, angle);
        self.points.iter_mut().for_each(|p| *p = (p.0 + to.0 - from.0, p.1 + to.1 - from.1));
        self.angle = half_turns(self.angle + angle);
    }
    /// The direction the layer has, which for a line is the direction of the line.
    pub fn direction(&self) -> f32 {
        if !self.is_line() {
            return self.angle;
        }
        let (a, b) = (self.points[0], self.points[1]);
        (b.1 - a.1).atan2(b.0 - a.0)
    }
    /// After changing `points`: keeps the unchanged ones in place in the picture, even though the
    /// middle around which they are turned was at `old` before.
    pub fn keep_place(&mut self, old: Point) {
        let new = self.area().center();
        let d = (old.0 - new.0, old.1 - new.1);
        let r = rotate(d, (0.0, 0.0), self.angle);
        self.points.iter_mut().for_each(|p| *p = (p.0 + d.0 - r.0, p.1 + d.1 - r.1));
    }
    pub fn is_line(&self) -> bool {
        matches!(self.kind, Kind::Line | Kind::Arrow)
    }
    /// Text and numbers take their size from the font.
    pub fn is_written(&self) -> bool {
        matches!(self.kind, Kind::Text | Kind::Number | Kind::Bubble)
    }
    /// Layers in which the user types.
    pub fn is_typed(&self) -> bool {
        matches!(self.kind, Kind::Text | Kind::Bubble)
    }
    /// Shown in the list of layers.
    pub fn title(&self) -> String {
        match self.kind {
            k if self.is_typed() && self.text.trim().is_empty() => k.name().into(),
            Kind::Text | Kind::Bubble => self.text.split_whitespace().collect::<Vec<_>>().join(" "),
            Kind::Number => format!("Number {}", self.text),
            k => k.name().into(),
        }
    }
    pub fn move_by(&mut self, dx: f32, dy: f32) {
        for p in &mut self.points {
            *p = (p.0 + dx, p.1 + dy);
        }
        self.pivot = self.pivot.map(|p| (p.0 + dx, p.1 + dy));
    }

    /// Whether a click at `p` means this layer. `near` is how far off it may be.
    pub fn hit(&self, p: Point, near: f32) -> bool {
        let p = self.to_layer(p);
        let a = self.area();
        let reach = near + self.size / 2.0;
        let on_path = || self.points.windows(2).any(|l| distance_to_line(p, l[0], l[1]) <= reach);
        match self.kind {
            Kind::Line | Kind::Arrow => on_path(),
            Kind::Pen => on_path() || self.points.len() == 1 && distance(p, self.points[0]) <= reach,
            // Only the outline counts, so that what is inside can be reached.
            Kind::Box if !self.filled => a.grow(reach).contains(p) && !a.grow(-reach).contains(p),
            Kind::Ellipse => {
                let d = ellipse_distance(p, a);
                if self.filled { d <= near } else { d.abs() <= reach }
            }
            Kind::Bubble => bubble_distance(p, self) <= near,
            _ => a.grow(near).contains(p),
        }
    }

    /// The points by which the layer can be resized. See `drag_handle`.
    pub fn handles(&self) -> Vec<Point> {
        if self.is_line() {
            return self.points.clone();
        }
        let a = self.area();
        let ((cx, cy), Area { left, top, right, bottom }) = (a.center(), a);
        let corners = [(left, top), (right, top), (right, bottom), (left, bottom)];
        let more = match self.kind {
            Kind::Bubble => vec![self.points[2]],
            _ if self.is_written() => Vec::new(),
            _ => vec![(cx, top), (right, cy), (cx, bottom), (left, cy)],
        };
        corners.into_iter().chain(more).map(|p| self.to_picture(p)).collect()
    }

    /// This layer with one handle moved to `to`. `even` keeps the proportions, or the angle of a
    /// line to steps of 45 degrees.
    pub fn drag_handle(&self, handle: usize, to: Point, even: bool) -> Layer {
        let mut l = self.clone();
        if self.is_line() {
            let other = self.points[1 - handle];
            l.points[handle] = if even { snap_angle(other, to) } else { to };
            return l;
        }
        if self.kind == Kind::Bubble && handle == 4 {
            l.set_tip(to);
            return l;
        }
        let a = self.area();
        let to = self.to_layer(to);
        // The corner or edge opposite the handle stays where it is.
        let fixed = [(a.right, a.bottom), (a.left, a.bottom), (a.left, a.top), (a.right, a.top)];
        let (from, moved, old) = match handle {
            0..4 => (fixed[handle], to, fixed[(handle + 2) % 4]),
            4 => ((a.left, a.bottom), (a.right, to.1), (a.right, a.top)),
            5 => ((a.left, a.top), (to.0, a.bottom), (a.right, a.bottom)),
            6 => ((a.left, a.top), (a.right, to.1), (a.right, a.bottom)),
            _ => ((a.right, a.top), (to.0, a.bottom), (a.left, a.bottom)),
        };
        let factor = |from: f32, old: f32, new: f32| if (old - from).abs() < 0.01 { 1.0 } else { (new - from) / (old - from) };
        let (mut sx, mut sy) = (factor(from.0, old.0, moved.0), factor(from.1, old.1, moved.1));
        if self.is_written() {
            // Letters keep their proportions, and grow or shrink with the box.
            let s = sx.max(sy).max(0.05);
            l.size = (self.size * s).clamp(6.0, 1000.0);
            (sx, sy) = (l.size / self.size, l.size / self.size);
        } else if even && handle < 4 {
            let s = sx.abs().max(sy.abs());
            (sx, sy) = (s * sx.signum(), s * sy.signum());
        }
        for p in &mut l.points {
            *p = (from.0 + (p.0 - from.0) * sx, from.1 + (p.1 - from.1) * sy);
        }
        l.keep_place(a.center());
        if let Some(tip) = self.tip() {
            l.set_tip(tip);
        }
        l
    }
}

pub fn distance(a: Point, b: Point) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

pub fn rotate(p: Point, around: Point, angle: f32) -> Point {
    if angle == 0.0 {
        return p; // exactly
    }
    let ((sin, cos), x, y) = (angle.sin_cos(), p.0 - around.0, p.1 - around.1);
    (around.0 + x * cos - y * sin, around.1 + x * sin + y * cos)
}

/// The same angle, from minus half a turn to half a turn.
pub fn half_turns(angle: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    (angle + PI).rem_euclid(TAU) - PI
}

/// Distance to a box with sharp corners; negative inside.
pub fn box_distance(p: Point, a: Area) -> f32 {
    (a.left - p.0).max(p.0 - a.right).max(a.top - p.1).max(p.1 - a.bottom)
}

pub fn triangle_distance(p: Point, a: Point, b: Point, c: Point) -> f32 {
    let edge = distance_to_line(p, a, b).min(distance_to_line(p, b, c)).min(distance_to_line(p, c, a));
    let side = |a: Point, b: Point| (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0);
    let (x, y, z) = (side(a, b), side(b, c), side(c, a));
    let inside = x >= 0.0 && y >= 0.0 && z >= 0.0 || x <= 0.0 && y <= 0.0 && z <= 0.0;
    if inside { -edge } else { edge }
}

/// Distance to a bubble that is not turned: a box with round corners and a tail.
pub fn bubble_distance(p: Point, l: &Layer) -> f32 {
    let (a, tip) = (l.area(), l.points[2]);
    let (c, short) = (a.center(), a.width().min(a.height()));
    let round = (l.size * 0.5).min(short / 2.0);
    let (x, y) = ((p.0 - c.0).abs() - a.width() / 2.0 + round, (p.1 - c.1).abs() - a.height() / 2.0 + round);
    let body = x.max(0.0).hypot(y.max(0.0)) + x.max(y).min(0.0) - round;
    if a.contains(tip) || short < 1.0 {
        return body;
    }
    // The tail starts inside the box, as close to its tip as its width allows.
    let half = short * 0.28;
    let near = |v: f32, from: f32, to: f32| v.clamp(from + half, to - half);
    let root = (near(tip.0, a.left, a.right), near(tip.1, a.top, a.bottom));
    let length = distance(root, tip);
    let (dx, dy) = ((tip.1 - root.1) / length * half, (root.0 - tip.0) / length * half);
    body.min(triangle_distance(p, tip, (root.0 + dx, root.1 + dy), (root.0 - dx, root.1 - dy)))
}

pub fn distance_to_line(p: Point, a: Point, b: Point) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let length = dx * dx + dy * dy;
    let t = if length == 0.0 { 0.0 } else { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / length).clamp(0.0, 1.0) };
    distance(p, (a.0 + t * dx, a.1 + t * dy))
}

/// How far outside the ellipse in `a` a point is; negative inside. Exact enough near the edge.
pub fn ellipse_distance(p: Point, a: Area) -> f32 {
    let (rx, ry) = ((a.width() / 2.0).max(0.5), (a.height() / 2.0).max(0.5));
    let (c, x, y) = (a.center(), p.0, p.1);
    let (x, y) = (x - c.0, y - c.1);
    let k = (x / rx).hypot(y / ry);
    let g = (x / (rx * rx)).hypot(y / (ry * ry));
    if g == 0.0 { -rx.min(ry) } else { k * (k - 1.0) / g }
}

/// The nearest point to `to` that lies at a multiple of 45 degrees from `from`.
pub fn snap_angle(from: Point, to: Point) -> Point {
    let step = std::f32::consts::FRAC_PI_4;
    let angle = ((to.1 - from.1).atan2(to.0 - from.0) / step).round() * step;
    let length = distance(from, to);
    (from.0 + length * angle.cos(), from.1 + length * angle.sin())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    Left,
    Right,
    FlipSideways,
    FlipUpDown,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Doc {
    /// The size of the original picture.
    pub source: (i32, i32),
    /// The original is first mirrored sideways if `flipped`, then turned right this many quarters.
    pub flipped: bool,
    pub quarters: u8,
    /// What to keep, in whole pixels: left, top, right, bottom.
    pub crop: Option<[i32; 4]>,
    /// From the bottom up.
    pub layers: Vec<Layer>,
}

impl Doc {
    pub fn new(w: i32, h: i32) -> Doc {
        Doc { source: (w, h), flipped: false, quarters: 0, crop: None, layers: Vec::new() }
    }
    /// The size of the turned picture, before cropping.
    pub fn size(&self) -> (i32, i32) {
        let (w, h) = self.source;
        if self.quarters % 2 == 0 { (w, h) } else { (h, w) }
    }
    /// The part that is kept.
    pub fn kept(&self) -> [i32; 4] {
        let (w, h) = self.size();
        self.crop.unwrap_or([0, 0, w, h])
    }
    /// The topmost visible layer at a point.
    pub fn layer_at(&self, p: Point, near: f32) -> Option<usize> {
        (0..self.layers.len()).rev().find(|i| !self.layers[*i].hidden && self.layers[*i].hit(p, near))
    }
    pub fn next_number(&self) -> String {
        let numbers = self.layers.iter().filter(|l| l.kind == Kind::Number);
        (numbers.filter_map(|l| l.text.parse::<u32>().ok()).max().unwrap_or(0) + 1).to_string()
    }

    /// Turns or mirrors everything. Text keeps its place but stays readable.
    pub fn turn(&mut self, t: Turn) {
        let (w, h) = self.size();
        let (w, h) = (w as f32, h as f32);
        let map = |(x, y): Point| match t {
            Turn::Left => (y, w - x),
            Turn::Right => (h - y, x),
            Turn::FlipSideways => (w - x, y),
            Turn::FlipUpDown => (x, h - y),
        };
        for l in &mut self.layers {
            let (tip, pivot) = (l.tip().map(map), l.pivot.map(map));
            if l.is_written() {
                let (from, to) = (l.area().center(), map(l.area().center()));
                l.move_by(to.0 - from.0, to.1 - from.1);
            } else {
                l.points = l.points.iter().map(|p| map(*p)).collect();
            }
            // Turning the picture and the layer give the same in any order. Mirroring reverses.
            if matches!(t, Turn::FlipSideways | Turn::FlipUpDown) {
                l.angle = -l.angle;
            }
            l.pivot = pivot;
            tip.into_iter().for_each(|p| l.set_tip(p));
        }
        if let Some([l, t, r, b]) = self.crop {
            let a = Area::around(&[map((l as f32, t as f32)), map((r as f32, b as f32))]);
            self.crop = Some([a.left as i32, a.top as i32, a.right as i32, a.bottom as i32]);
        }
        // Mirroring after turning is the same as turning the other way after mirroring.
        let q = self.quarters;
        (self.flipped, self.quarters) = match t {
            Turn::Left => (self.flipped, (q + 3) % 4),
            Turn::Right => (self.flipped, (q + 1) % 4),
            Turn::FlipSideways => (!self.flipped, (4 - q) % 4),
            Turn::FlipUpDown => (!self.flipped, (6 - q) % 4),
        };
    }

    /// Crops to an area, limited to the picture. The whole picture means no crop.
    pub fn set_crop(&mut self, a: Area) {
        let (w, h) = self.size();
        let left = (a.left.round() as i32).clamp(0, w - 1);
        let top = (a.top.round() as i32).clamp(0, h - 1);
        let right = (a.right.round() as i32).clamp(left + 1, w);
        let bottom = (a.bottom.round() as i32).clamp(top + 1, h);
        let c = [left, top, right, bottom];
        self.crop = (c != [0, 0, w, h]).then_some(c);
    }

    pub fn to_text(&self) -> String {
        let mut s = format!("size={},{}\nturn={},{}\n", self.source.0, self.source.1, self.flipped as u8, self.quarters);
        if let Some(c) = self.crop {
            s += &format!("crop={},{},{},{}\n", c[0], c[1], c[2], c[3]);
        }
        for l in &self.layers {
            let points: Vec<String> = l.points.iter().map(|p| format!("{},{}", p.0, p.1)).collect();
            let flags = [l.filled, l.hidden, l.bold, l.italic].map(|f| if f { '1' } else { '0' });
            s += &format!(
                "layer={} {:06x} {} {} {} {} {}",
                l.kind.name(), l.color, l.size, flags.iter().collect::<String>(),
                points.join(";"), escape(&l.font), escape(&l.text)
            );
            if l.angle != 0.0 || l.pivot.is_some() {
                s += &format!(" {}", l.angle);
                s += &l.pivot.map(|p| format!(" {},{}", p.0, p.1)).unwrap_or_default();
            }
            s.push('\n');
        }
        s
    }

    /// Reads what `to_text` wrote. None if it is damaged.
    pub fn parse(text: &str) -> Option<Doc> {
        let mut doc: Option<Doc> = None;
        for (key, value) in text.lines().filter_map(|l| l.split_once('=')) {
            let numbers = || value.split(',').map(|v| v.parse::<i32>().ok()).collect::<Option<Vec<_>>>();
            match (key, &mut doc) {
                ("size", None) => {
                    let &[w, h] = numbers()?.as_slice() else { return None };
                    doc = (w > 0 && h > 0).then(|| Doc::new(w, h));
                }
                ("turn", Some(d)) => {
                    let &[f, q] = numbers()?.as_slice() else { return None };
                    (d.flipped, d.quarters) = (f == 1, q.rem_euclid(4) as u8);
                }
                ("crop", Some(d)) => {
                    let &[l, t, r, b] = numbers()?.as_slice() else { return None };
                    d.set_crop(Area { left: l as f32, top: t as f32, right: r as f32, bottom: b as f32 });
                }
                ("layer", Some(d)) => d.layers.push(parse_layer(value)?),
                _ => {}
            }
        }
        doc
    }
}

fn parse_layer(value: &str) -> Option<Layer> {
    let parts: Vec<&str> = value.split(' ').collect();
    let &[kind, color, size, flags, points, font, text, ref turned @ ..] = parts.as_slice() else { return None };
    let number = |v: &str| v.parse::<f32>().ok().filter(|v| v.abs() < 1e6); // also refuses NaN
    let point = |p: &str| p.split_once(',').and_then(|(x, y)| Some((number(x)?, number(y)?)));
    let points = points
        .split(';')
        .map(point)
        .collect::<Option<Vec<Point>>>()?;
    let kind = KINDS.iter().find(|k| k.1 == kind)?.0;
    if points.len() != if kind == Kind::Bubble { 3 } else { 2 } && kind != Kind::Pen {
        return None;
    }
    let angle = turned.first().map_or(Some(0.0), |a| number(a))?;
    let pivot = match turned.get(1) {
        Some(p) => Some(point(p)?),
        None => None,
    };
    let flag = |i: usize| flags.as_bytes().get(i) == Some(&b'1');
    Some(Layer {
        kind,
        points,
        angle,
        pivot,
        color: u32::from_str_radix(color, 16).ok()? & 0xff_ffff,
        size: number(size)?.clamp(1.0, 1000.0),
        filled: flag(0),
        hidden: flag(1),
        bold: flag(2),
        italic: flag(3),
        font: unescape(font),
        text: unescape(text),
    })
}

/// Text without spaces and line breaks, so that it can be one word on a line.
fn escape(text: &str) -> String {
    let mut s = String::new();
    for c in text.chars() {
        match c {
            '%' => s.push_str("%25"),
            ' ' => s.push_str("%20"),
            '\n' => s.push_str("%0A"),
            c if c.is_control() || c.is_whitespace() => s.push_str("%20"),
            c => s.push(c),
        }
    }
    s
}

fn unescape(text: &str) -> String {
    text.replace("%0A", "\n").replace("%20", " ").replace("%25", "%")
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn layer(kind: Kind, a: Point, b: Point) -> Layer {
        Layer {
            kind,
            points: if kind == Kind::Bubble { vec![a, b, (b.0 + 20.0, b.1 + 30.0)] } else { vec![a, b] },
            angle: 0.0,
            pivot: None,
            color: 0xff0000,
            size: 4.0,
            filled: false,
            hidden: false,
            text: String::new(),
            font: "Segoe UI".into(),
            bold: false,
            italic: false,
        }
    }

    #[test]
    fn documents_survive_saving() {
        let mut d = Doc::new(300, 200);
        d.turn(Turn::Right);
        d.set_crop(Area { left: 10.0, top: 20.0, right: 90.0, bottom: 200.0 });
        let mut t = layer(Kind::Text, (1.5, -2.25), (100.0, 40.0));
        t.text = "100% sure = \"yes\"\nsecond line %20 é漢".into();
        (t.bold, t.hidden, t.font) = (true, true, "Times New Roman".into());
        d.layers.push(t);
        d.layers.push(layer(Kind::Box, (1.0, 2.0), (3.0, 4.0)));
        let mut pen = layer(Kind::Pen, (0.1, 0.2), (5.0, 6.0));
        pen.points.extend([(7.0, 8.0), (9.0, 1.0)]);
        d.layers.push(pen);
        d.layers.push(layer(Kind::Text, (0.0, 0.0), (0.0, 0.0))); // no text at all
        let mut b = layer(Kind::Bubble, (0.0, 0.0), (50.0, 20.0));
        b.turn_by(0.3);
        d.layers.push(b.clone());
        b.pivot = Some((-4.5, 7.0));
        d.layers.push(b);
        assert_eq!(Doc::parse(&d.to_text()), Some(d));
    }

    #[test]
    fn damaged_documents_are_refused() {
        for bad in [
            "", "junk", "size=0,5", "size=5", "layer=Box ff0000 1 0000 1,1;2,2 x y",
            "size=5,5\nlayer=Box ff0000 1 0000 1,1 x y", "size=5,5\nlayer=Box ff0000 NaN 0000 1,1;2,2 x y",
            "size=5,5\nlayer=Star ff0000 1 0000 1,1;2,2 x y", "size=5,5\nlayer=Box",
            "size=5,5\nlayer=Pen ff0000 1 0000  x y", "size=5,5\nlayer=Box ff0000 1 0000 1,1;2,2 x y inf",
            "size=5,5\nlayer=Box ff0000 1 0000 1,1;2,2 x y 1 2", "size=5,5\nlayer=Bubble ff0000 1 0000 1,1;2,2 x y", "size=5,5\ncrop=1,2,x,4",
        ] {
            assert_eq!(Doc::parse(bad), None, "{bad:?}");
        }
        // A crop outside the picture is brought back inside.
        assert_eq!(Doc::parse("size=5,5\ncrop=-9,2,99,1").unwrap().crop, Some([0, 2, 5, 3]));
    }

    #[test]
    fn four_turns_and_double_flips_change_nothing() {
        let mut d = Doc::new(300, 200);
        d.crop = Some([10, 20, 110, 70]);
        d.layers = vec![layer(Kind::Arrow, (10.0, 20.0), (30.0, 40.0)), layer(Kind::Text, (5.0, 6.0), (50.0, 26.0))];
        let start = d.clone();
        for turns in [vec![Turn::Right; 4], vec![Turn::Left; 4], vec![Turn::Left, Turn::Right], vec![Turn::FlipSideways; 2],
            vec![Turn::FlipUpDown; 2], vec![Turn::FlipSideways, Turn::FlipUpDown, Turn::Right, Turn::Right],
            vec![Turn::Right, Turn::FlipSideways, Turn::Right, Turn::FlipSideways]]
        {
            for t in &turns {
                d.turn(*t);
            }
            assert_eq!(d, start, "{turns:?}");
        }
        d.turn(Turn::Right);
        assert_eq!((d.size(), d.crop), ((200, 300), Some([130, 10, 180, 110])));
        assert_eq!(d.layers[0].points, [(180.0, 10.0), (160.0, 30.0)]);
        assert_eq!((d.layers[1].area().width(), d.layers[1].area().height()), (45.0, 20.0)); // upright
    }

    #[test]
    fn clicks_find_the_right_layer() {
        let mut d = Doc::new(300, 200);
        d.layers = vec![
            layer(Kind::Highlight, (0.0, 0.0), (100.0, 100.0)),
            layer(Kind::Box, (10.0, 10.0), (90.0, 90.0)),
            layer(Kind::Ellipse, (100.0, 0.0), (200.0, 100.0)),
            layer(Kind::Arrow, (200.0, 200.0), (300.0, 100.0)),
        ];
        assert_eq!(d.layer_at((50.0, 50.0), 3.0), Some(0)); // through the hollow box
        assert_eq!(d.layer_at((12.0, 50.0), 3.0), Some(1));
        assert_eq!(d.layer_at((150.0, 2.0), 3.0), Some(2));
        assert_eq!(d.layer_at((150.0, 50.0), 3.0), None);
        assert_eq!(d.layer_at((251.0, 150.0), 3.0), Some(3));
        assert_eq!(d.layer_at((280.0, 180.0), 3.0), None);
        d.layers[0].hidden = true;
        assert_eq!(d.layer_at((50.0, 50.0), 3.0), None);
    }

    #[test]
    fn handles_resize() {
        let b = layer(Kind::Box, (10.0, 10.0), (30.0, 20.0));
        assert_eq!(b.drag_handle(2, (50.0, 40.0), false).points, [(10.0, 10.0), (50.0, 40.0)]);
        assert_eq!(b.drag_handle(0, (0.0, 5.0), false).points, [(0.0, 5.0), (30.0, 20.0)]);
        assert_eq!(b.drag_handle(5, (60.0, 99.0), false).points, [(10.0, 10.0), (60.0, 20.0)]);
        assert_eq!(b.drag_handle(4, (99.0, 0.0), false).points, [(10.0, 0.0), (30.0, 20.0)]);
        assert_eq!(b.drag_handle(2, (50.0, 21.0), true).points, [(10.0, 10.0), (50.0, 30.0)]);
        // Past the opposite corner it turns inside out instead of getting stuck.
        assert_eq!(b.drag_handle(2, (0.0, 0.0), false).area(), Area { left: 0.0, top: 0.0, right: 10.0, bottom: 10.0 });
        let l = layer(Kind::Line, (0.0, 0.0), (10.0, 0.0));
        let snapped = l.drag_handle(1, (10.0, 9.0), true).points[1];
        assert!((snapped.0 - snapped.1).abs() < 0.001);
        let mut t = layer(Kind::Text, (0.0, 0.0), (100.0, 20.0));
        t.size = 20.0;
        let t = t.drag_handle(2, (200.0, 30.0), false);
        assert_eq!((t.size, t.points[1]), (40.0, (200.0, 40.0)));
        // A shape without any width can still be resized.
        assert!(layer(Kind::Box, (5.0, 5.0), (5.0, 5.0)).drag_handle(2, (9.0, 9.0), false).points[1].0.is_finite());
    }

    fn same(a: Point, b: Point) {
        assert!(distance(a, b) < 0.01, "{a:?} is not {b:?}");
    }

    #[test]
    fn layers_turn_around_their_pivot() {
        let quarter = std::f32::consts::FRAC_PI_2;
        for kind in [Kind::Box, Kind::Line, Kind::Pen, Kind::Text, Kind::Bubble] {
            // Around its middle, the middle stays. Around a corner, that corner stays.
            let mut l = layer(kind, (10.0, 10.0), (50.0, 30.0));
            let corner = l.handles()[0];
            l.turn_by(quarter);
            same(l.area().center(), (30.0, 20.0));
            same(l.handles()[0], (40.0, 0.0));
            l.turn_by(-quarter);
            same(l.handles()[0], corner);
            l.pivot = Some(corner);
            for _ in 0..3 {
                l.turn_by(0.4);
                same(l.handles()[0], corner);
            }
            l.move_by(5.0, 6.0);
            same(l.pivot(), (15.0, 16.0));
        }
        let mut b = layer(Kind::Box, (0.0, 0.0), (100.0, 10.0));
        b.filled = true;
        b.turn_by(quarter);
        assert!(b.hit((50.0, 50.0), 0.0) && !b.hit((90.0, 5.0), 0.0));
        b.turn_by(quarter * 7.0);
        assert!(b.angle.abs() < 0.001);
    }

    #[test]
    fn turned_layers_resize_from_the_opposite_side() {
        for (kind, handle, opposite) in [(Kind::Box, 2, 0), (Kind::Box, 1, 3), (Kind::Box, 5, 7), (Kind::Box, 4, 6), (Kind::Bubble, 2, 0)] {
            let mut l = layer(kind, (10.0, 10.0), (50.0, 30.0));
            l.size = 20.0;
            l.turn_by(0.5);
            let from = l.handles()[handle];
            let new = l.drag_handle(handle, (from.0 + 9.0, from.1 + 8.0), false);
            same(new.handles()[opposite], l.handles()[opposite]);
            assert_eq!(new.angle, l.angle);
            if let Some(tip) = l.tip() {
                same(new.tip().unwrap(), tip);
                same(l.drag_handle(4, (1.0, 2.0), false).tip().unwrap(), (1.0, 2.0));
            }
        }
    }

    #[test]
    fn turned_layers_follow_the_picture() {
        for kind in [Kind::Box, Kind::Pen, Kind::Bubble] {
            let mut d = Doc::new(300, 200);
            let mut l = layer(kind, (10.0, 10.0), (50.0, 30.0));
            l.turn_by(0.5);
            l.pivot = Some((70.0, 80.0));
            d.layers = vec![l.clone()];
            for t in [Turn::Right, Turn::FlipSideways, Turn::Left, Turn::FlipUpDown, Turn::Left, Turn::Right] {
                d.turn(t);
            }
            let now = &d.layers[0];
            same(now.pivot(), l.pivot());
            assert!((now.angle - l.angle).abs() < 0.001);
            now.handles().iter().zip(l.handles()).for_each(|(a, b)| same(*a, b));
        }
        let mut d = Doc::new(300, 200);
        d.layers = vec![layer(Kind::Bubble, (10.0, 10.0), (50.0, 30.0))];
        d.turn(Turn::Right);
        same(d.layers[0].tip().unwrap(), (140.0, 70.0)); // still points at the same thing
    }

    #[test]
    fn numbers_count_up() {
        let mut d = Doc::new(9, 9);
        assert_eq!(d.next_number(), "1");
        let mut n = layer(Kind::Number, (0.0, 0.0), (1.0, 1.0));
        n.text = "4".into();
        d.layers.push(n);
        assert_eq!(d.next_number(), "5");
    }
}
