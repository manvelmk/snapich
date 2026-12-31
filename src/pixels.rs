//! Platform-independent image and selection logic.

/// Half-open rectangle in image coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    /// The area covered by a drag, including the pixels under both ends,
    /// clamped to a `w` x `h` image.
    pub fn from_drag(a: (i32, i32), b: (i32, i32), w: i32, h: i32) -> Rect {
        Rect {
            left: a.0.min(b.0).clamp(0, w),
            top: a.1.min(b.1).clamp(0, h),
            right: (a.0.max(b.0) + 1).clamp(0, w),
            bottom: (a.1.max(b.1) + 1).clamp(0, h),
        }
    }
    pub fn width(&self) -> i32 {
        self.right - self.left
    }
    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }
    pub fn is_empty(&self) -> bool {
        self.width() <= 0 || self.height() <= 0
    }
    pub fn contains(&self, p: (i32, i32)) -> bool {
        p.0 >= self.left && p.0 < self.right && p.1 >= self.top && p.1 < self.bottom
    }
    pub fn intersect(&self, o: &Rect) -> Rect {
        Rect {
            left: self.left.max(o.left),
            top: self.top.max(o.top),
            right: self.right.min(o.right),
            bottom: self.bottom.min(o.bottom),
        }
    }
    pub fn offset(&self, dx: i32, dy: i32) -> Rect {
        Rect {
            left: self.left + dx,
            top: self.top + dy,
            right: self.right + dx,
            bottom: self.bottom + dy,
        }
    }
    /// The same size, moved as little as possible to be inside `o`. In the middle if it is too large.
    pub fn inside(&self, o: &Rect) -> Rect {
        let to = |from: i32, len: i32, low: i32, high: i32| {
            if len > high - low { (low + high - len) / 2 } else { from.clamp(low, high - len) }
        };
        let (w, h) = (self.width(), self.height());
        let (left, top) = (to(self.left, w, o.left, o.right), to(self.top, h, o.top, o.bottom));
        Rect { left, top, right: left + w, bottom: top + h }
    }
    /// The nearest point inside this rectangle, which must not be empty.
    pub fn nearest(&self, p: (i32, i32)) -> (i32, i32) {
        (p.0.clamp(self.left, self.right - 1), p.1.clamp(self.top, self.bottom - 1))
    }
}

/// Copies `r` out of a top-down BGRA image `w` pixels wide, as tightly packed RGB.
pub fn crop_rgb(bgra: &[u8], w: i32, r: Rect) -> Vec<u8> {
    let mut out = Vec::with_capacity((r.width() * r.height() * 3) as usize);
    for y in r.top..r.bottom {
        let start = (y as usize * w as usize + r.left as usize) * 4;
        for p in bgra[start..start + r.width() as usize * 4].chunks_exact(4) {
            out.extend_from_slice(&[p[2], p[1], p[0]]);
        }
    }
    out
}

/// Builds the contents of a CF_DIB clipboard block: header plus bottom-up 24-bit BGR rows.
/// 24-bit avoids apps that treat a zero alpha byte as fully transparent.
pub fn dib_from_rgb(rgb: &[u8], w: i32, h: i32) -> Vec<u8> {
    let row = w as usize * 3;
    let stride = (row + 3) & !3;
    let size = stride * h as usize;
    let mut out = Vec::with_capacity(40 + size);
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&w.to_le_bytes());
    out.extend_from_slice(&h.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&24u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(size as u32).to_le_bytes());
    out.extend_from_slice(&[0; 16]);
    for line in rgb.chunks_exact(row).rev() {
        for p in line.chunks_exact(3) {
            out.extend_from_slice(&[p[2], p[1], p[0]]);
        }
        out.resize(out.len() + stride - row, 0);
    }
    out
}

/// What black becomes in the dimmed copy of the screen.
const TEAL: u32 = 0x00_2e32;

/// Writes a copy of `src` in half brightness and tinted dark teal into `dst`, split across a few threads.
pub fn dim(src: &[u32], dst: &mut [u32]) {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    let chunk = src.len().div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        for (d, s) in dst.chunks_mut(chunk).zip(src.chunks(chunk)) {
            scope.spawn(move || {
                for (d, s) in d.iter_mut().zip(s) {
                    *d = ((s >> 1) & 0x007f_7f7f) + TEAL; // at most 0x7f + 0x32, so no channel overflows
                }
            });
        }
    });
}

/// The size to record at: even, as video needs, and small enough for every H.264 encoder.
pub fn video_size(w: i32, h: i32) -> (i32, i32) {
    let scale = (4096.0 / w as f64).min(2304.0 / h as f64).min(1.0);
    // Portrait screens are taller than 2304 but have no more pixels than landscape ones.
    let scale = if h > w { (2304.0 / w as f64).min(4096.0 / h as f64).min(1.0) } else { scale };
    let even = |v: i32| (((v as f64 * scale) as i32) & !1).max(64);
    (even(w), even(h))
}

/// Converts top-down BGRA to NV12, the format video encoders take: full size brightness, then
/// colour at half size. BT.709, limited range. Both sizes must be even.
pub fn bgra_to_nv12(bgra: &[u32], w: usize, h: usize, out: &mut Vec<u8>) {
    out.resize(w * h * 3 / 2, 0);
    let (luma, chroma) = out.split_at_mut(w * h);
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(4));
    let rows = (h / 2).div_ceil(threads).max(1) * 2; // whole pairs of rows for each thread
    std::thread::scope(|scope| {
        let parts = bgra.chunks(rows * w).zip(luma.chunks_mut(rows * w)).zip(chroma.chunks_mut(rows / 2 * w));
        for ((src, luma), chroma) in parts {
            scope.spawn(move || nv12_rows(src, w, luma, chroma));
        }
    });
}

fn nv12_rows(src: &[u32], w: usize, luma: &mut [u8], chroma: &mut [u8]) {
    let split = |p: u32| ((p >> 16 & 255) as i32, (p >> 8 & 255) as i32, (p & 255) as i32);
    for (y, p) in luma.iter_mut().zip(src) {
        let (r, g, b) = split(*p);
        *y = (16 + ((47 * r + 157 * g + 16 * b + 128) >> 8)) as u8;
    }
    for (pair, uv) in src.chunks(2 * w).zip(chroma.chunks_mut(w)) {
        let (top, bottom) = pair.split_at(w);
        for ((t, b), uv) in top.chunks(2).zip(bottom.chunks(2)).zip(uv.chunks_mut(2)) {
            let (mut rs, mut gs, mut bs) = (0, 0, 0);
            for p in [t[0], t[1], b[0], b[1]] {
                let (r, g, b) = split(p);
                (rs, gs, bs) = (rs + r, gs + g, bs + b);
            }
            uv[0] = (128 + ((-26 * rs - 86 * gs + 112 * bs + 512) >> 10)) as u8;
            uv[1] = (128 + ((112 * rs - 102 * gs - 10 * bs + 512) >> 10)) as u8;
        }
    }
}

/// A smaller copy that fits in `room`, as 0x00RRGGBB with its size. Never larger than the original.
pub fn shrink(rgb: &[u8], w: i32, h: i32, room: (i32, i32)) -> (Vec<u32>, i32, i32) {
    let scale = (room.0 as f64 / w as f64).min(room.1 as f64 / h as f64).min(1.0);
    let small = |v: i32| ((v as f64 * scale).round() as usize).max(1);
    let (w, h, sw, sh) = (w as usize, h as usize, small(w), small(h));
    let mut out = Vec::with_capacity(sw * sh);
    for y in 0..sh {
        let (top, bottom) = (y * h / sh, ((y + 1) * h / sh).max(y * h / sh + 1));
        for x in 0..sw {
            let (left, right) = (x * w / sw, ((x + 1) * w / sw).max(x * w / sw + 1));
            let mut sum = [0u64; 3];
            for row in top..bottom {
                for p in rgb[(row * w + left) * 3..(row * w + right) * 3].chunks(3) {
                    (0..3).for_each(|i| sum[i] += p[i] as u64);
                }
            }
            let [r, g, b] = sum.map(|s| (s / ((right - left) * (bottom - top)) as u64) as u32);
            out.push(r << 16 | g << 8 | b);
        }
    }
    (out, sw as i32, sh as i32)
}

/// The same for a video picture as `bgra_to_nv12` makes it.
pub fn shrink_nv12(nv12: &[u8], w: usize, h: usize, room: (i32, i32)) -> (Vec<u32>, i32, i32) {
    let scale = (room.0 as f64 / w as f64).min(room.1 as f64 / h as f64).min(1.0);
    let small = |v: usize| ((v as f64 * scale).round() as usize).max(1);
    let (sw, sh) = (small(w), small(h));
    let (luma, chroma) = nv12.split_at(w * h);
    let mut out = Vec::with_capacity(sw * sh);
    for y in 0..sh {
        let (top, bottom) = (y * h / sh, ((y + 1) * h / sh).max(y * h / sh + 1));
        for x in 0..sw {
            let (left, right) = (x * w / sw, ((x + 1) * w / sw).max(x * w / sw + 1));
            let sum: u32 = (top..bottom).flat_map(|r| &luma[r * w + left..r * w + right]).map(|v| *v as u32).sum();
            let brightness = sum as f32 / ((right - left) * (bottom - top)) as f32;
            let at = (top + bottom) / 4 * w + (left + right) / 4 * 2;
            let [u, v] = [at, at + 1].map(|i| chroma[i.min(chroma.len() - 1)] as f32 - 128.0);
            let l = (brightness - 16.0) * 1.1644;
            let color = [l + 1.7927 * v, l - 0.2132 * u - 0.5329 * v, l + 2.1124 * u].map(|c| c.round().clamp(0.0, 255.0) as u32);
            out.push(color[0] << 16 | color[1] << 8 | color[2]);
        }
    }
    (out, sw as i32, sh as i32)
}

pub fn encode_png(rgb: &[u8], w: i32, h: i32) -> Result<Vec<u8>, png::EncodingError> {
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, w as u32, h as u32);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_compression(png::Compression::Fast);
    enc.write_header()?.write_image_data(rgb)?;
    Ok(out)
}

pub fn encode_jpeg(rgb: &[u8], w: i32, h: i32) -> Result<Vec<u8>, String> {
    let (Ok(w), Ok(h)) = (u16::try_from(w), u16::try_from(h)) else {
        return Err("the image is too large for JPEG".into());
    };
    let mut out = Vec::new();
    jpeg_encoder::Encoder::new(&mut out, 90)
        .encode(rgb, w, h, jpeg_encoder::ColorType::Rgb)
        .map_err(|e| e.to_string())?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_sizes_are_even_and_within_limits() {
        assert_eq!(video_size(2560, 1600), (2560, 1600));
        assert_eq!(video_size(301, 151), (300, 150));
        assert_eq!(video_size(5120, 1440), (4096, 1152));
        assert_eq!(video_size(1440, 2560), (1440, 2560));
        assert_eq!(video_size(10, 10), (64, 64));
    }

    #[test]
    fn small_video_pictures_keep_their_colours() {
        let row = [[0xffffff; 8], [0; 8], [0xff0000; 8], [0x0000ff; 8]].concat();
        let mut nv12 = Vec::new();
        bgra_to_nv12(&row.repeat(16), 32, 16, &mut nv12);
        let (small, w, h) = shrink_nv12(&nv12, 32, 16, (4, 100));
        assert_eq!((w, h), (4, 2));
        for (got, want) in small.iter().zip([0xffffff, 0, 0xff0000, 0x0000ff].repeat(2)) {
            let off = (0..3).map(|i| ((got >> (i * 8) & 255) as i32 - (want >> (i * 8) & 255) as i32).abs()).max();
            assert!(off <= Some(3), "{got:06x} instead of {want:06x}");
        }
    }

    #[test]
    fn nv12_has_the_standard_colours() {
        // White, black, red and blue, each filling a 2x2 block, across several thread splits.
        for h in [2, 4, 14, 34] {
            let row = [0xffffff, 0xffffff, 0, 0, 0xff0000, 0xff0000, 0x0000ff, 0x0000ff];
            let src = row.repeat(h);
            let mut out = Vec::new();
            bgra_to_nv12(&src, 8, h, &mut out);
            assert_eq!(out.len(), 8 * h * 3 / 2);
            for y in 0..h {
                assert_eq!(out[y * 8..y * 8 + 8], [235, 235, 16, 16, 63, 63, 32, 32]);
            }
            for y in 0..h / 2 {
                let at = 8 * h + y * 8;
                assert_eq!(out[at..at + 8], [128, 128, 128, 128, 102, 240, 240, 118]);
            }
        }
    }

    #[test]
    fn rect_helpers() {
        let r = Rect { left: 10, top: 20, right: 30, bottom: 40 };
        assert!(r.contains((10, 20)) && !r.contains((30, 20)));
        assert_eq!(r.nearest((100, 0)), (29, 20));
        assert!(r.intersect(&r.offset(20, 0)).is_empty());
        assert_eq!(r.intersect(&r.offset(5, 5)), Rect { left: 15, top: 25, right: 30, bottom: 40 });
    }

    #[test]
    fn jpeg_is_written() {
        let bytes = encode_jpeg(&[200; 16 * 16 * 3], 16, 16).unwrap();
        assert!(bytes.starts_with(&[0xff, 0xd8]) && bytes.ends_with(&[0xff, 0xd9]));
        assert!(encode_jpeg(&[], 70_000, 1).is_err());
    }

    #[test]
    fn drag_works_in_any_direction_and_reaches_edges() {
        let want = Rect { left: 2, top: 3, right: 10, bottom: 8 };
        assert_eq!(Rect::from_drag((2, 3), (9, 7), 10, 8), want);
        assert_eq!(Rect::from_drag((9, 7), (2, 3), 10, 8), want);
        assert_eq!(Rect::from_drag((2, 7), (500, 3), 10, 8), want);
        let r = Rect::from_drag((-5, -5), (0, 0), 10, 8);
        assert_eq!((r.width(), r.height()), (1, 1));
    }

    #[test]
    fn crop_picks_the_right_pixels_and_swaps_channels() {
        // 3x2 image; each pixel is (B, G, R, A) = (i, i + 10, i + 20, 0)
        let img: Vec<u8> = (0..6u8).flat_map(|i| [i, i + 10, i + 20, 0]).collect();
        let r = Rect { left: 1, top: 0, right: 3, bottom: 2 };
        assert_eq!(crop_rgb(&img, 3, r), [21, 11, 1, 22, 12, 2, 24, 14, 4, 25, 15, 5]);
    }

    #[test]
    fn dib_is_bottom_up_bgr_and_padded() {
        let d = dib_from_rgb(&[1, 2, 3, 4, 5, 6], 1, 2);
        assert_eq!(d.len(), 48);
        assert_eq!(&d[40..], [6, 5, 4, 0, 3, 2, 1, 0]);
    }

    #[test]
    fn shrinking_averages_and_fits() {
        let rgb = [[200, 0, 0], [100, 0, 0], [0, 40, 0], [0, 0, 60]].concat().repeat(2); // 4 x 2
        assert_eq!(shrink(&rgb, 4, 2, (2, 9)), (vec![150 << 16, 20 << 8 | 30], 2, 1));
        assert_eq!(shrink(&rgb, 4, 2, (99, 99)).0[3], 60); // not enlarged
        assert_eq!(shrink(&vec![7; 3 * 5000], 5000, 1, (240, 150)).0, vec![0x070707; 240]);
    }

    #[test]
    fn inside_moves_no_further_than_needed() {
        let r = |left, top, right, bottom| Rect { left, top, right, bottom };
        let o = r(10, 10, 110, 60);
        assert_eq!(r(20, 20, 40, 40).inside(&o), r(20, 20, 40, 40));
        assert_eq!(r(-50, 50, -30, 70).inside(&o), r(10, 40, 30, 60));
        assert_eq!(r(0, 0, 200, 20).inside(&o), r(-40, 10, 160, 30));
    }

    #[test]
    fn dim_halves_each_channel_and_adds_teal() {
        let mut out = [0];
        dim(&[0xffff_8001], &mut out);
        assert_eq!(out, [0x007f_6e32]);

        // Large enough to be split, with a length no thread count divides evenly.
        let src: Vec<u32> = (0..100_003).collect();
        let mut out = vec![0; src.len()];
        dim(&src, &mut out);
        assert!(src.iter().zip(&out).all(|(s, d)| *d == ((s >> 1) & 0x007f_7f7f) + TEAL));
    }

    #[test]
    fn png_round_trips() {
        let rgb = [1, 2, 3, 4, 5, 6];
        let bytes = encode_png(&rgb, 2, 1).unwrap();
        let mut r = png::Decoder::new(std::io::Cursor::new(bytes)).read_info().unwrap();
        let mut buf = vec![0; r.output_buffer_size().unwrap()];
        r.next_frame(&mut buf).unwrap();
        assert_eq!(buf, rgb);
    }
}
