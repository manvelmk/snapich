//! How edits are kept after saving. The saved image is an ordinary file with everything drawn
//! into it, and carries only a random number. The original and the layers are in a separate file
//! with that number, so that sharing the image never gives away what was blurred or cropped.

use crate::doc::Doc;

const MARK: &[u8] = b"Snapich-Edit\0";
const HEADER: &[u8] = b"Snapich edit 1\n";
/// The extension of the files with the original and the layers.
pub const EXTENSION: &str = "snapich";

/// The original file and the edits to it.
pub struct Project {
    pub doc: Doc,
    pub original: Vec<u8>,
    /// The checksum of the image that was saved with it.
    image: u64,
}

pub fn pack(doc: &Doc, original: &[u8], saved_image: &[u8]) -> Vec<u8> {
    let text = format!("image={:016x}\n{}", checksum(saved_image), doc.to_text());
    [HEADER, &(text.len() as u32).to_le_bytes(), text.as_bytes(), original].concat()
}

pub fn unpack(file: &[u8]) -> Option<Project> {
    let rest = file.strip_prefix(HEADER)?;
    let (len, rest) = rest.split_first_chunk::<4>()?;
    let (text, original) = rest.split_at_checked(u32::from_le_bytes(*len) as usize)?;
    let text = std::str::from_utf8(text).ok()?;
    let image = text.lines().find_map(|l| l.strip_prefix("image="))?;
    Some(Project { doc: Doc::parse(text)?, original: original.into(), image: u64::from_str_radix(image, 16).ok()? })
}

impl Project {
    /// False if another program has changed the image since. Its version then counts.
    pub fn belongs_to(&self, image: &[u8]) -> bool {
        self.image == checksum(image)
    }
}

pub fn checksum(bytes: &[u8]) -> u64 {
    // FNV-1a over whole words, for speed; the length tells files apart that end in zeros.
    let mut h = 0xcbf2_9ce4_8422_2325 ^ bytes.len() as u64;
    for c in bytes.chunks(8) {
        let mut word = [0; 8];
        word[..c.len()].copy_from_slice(c);
        h = (h ^ u64::from_le_bytes(word)).wrapping_mul(0x100_0000_01b3);
        h ^= h >> 29;
    }
    h
}

/// Puts the number into a PNG or JPEG file, as a comment that other programs ignore.
pub fn mark(image: &[u8], id: &str) -> Vec<u8> {
    let content = [MARK, id.as_bytes()].concat();
    if image.starts_with(b"\x89PNG") {
        // After the header chunk, which always has the same size.
        let mut chunk = (content.len() as u32).to_be_bytes().to_vec();
        chunk.extend_from_slice(b"tEXt");
        chunk.extend_from_slice(&content);
        chunk.extend_from_slice(&crc(&chunk[4..]).to_be_bytes());
        return [&image[..33], &chunk, &image[33..]].concat();
    }
    // After the first segment, which has to stay first.
    let at = 4 + u16::from_be_bytes([image[4], image[5]]) as usize;
    let len = (content.len() as u16 + 2).to_be_bytes();
    [&image[..at], &[0xff, 0xfe], &len, &content, &image[at..]].concat()
}

/// The number in an image that Snapich has edited.
pub fn find_mark(image: &[u8]) -> Option<String> {
    // Near the start in both formats. Other programs may have put something before it.
    let start = &image[..image.len().min(64 * 1024)];
    let at = start.windows(MARK.len()).position(|w| w == MARK)? + MARK.len();
    let id = start.get(at..at + 16)?;
    // It becomes part of a file name, so nothing but digits will do.
    id.iter().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')).then(|| String::from_utf8_lossy(id).into_owned())
}

fn crc(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0u32, |crc, b| {
        (0..8).fold(crc ^ *b as u32, |c, _| if c & 1 == 1 { c >> 1 ^ 0xedb8_8320 } else { c >> 1 })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pixels::{encode_jpeg, encode_png};

    const ID: &str = "0123456789abcdef";

    #[test]
    fn marked_images_still_open_and_give_the_number_back() {
        let rgb: Vec<u8> = (0..30 * 20 * 3).map(|i| i as u8).collect();
        let png = encode_png(&rgb, 30, 20).unwrap();
        let marked = mark(&png, ID);
        let mut reader = png::Decoder::new(std::io::Cursor::new(&marked)).read_info().unwrap();
        let mut out = vec![0; reader.output_buffer_size().unwrap()];
        reader.next_frame(&mut out).unwrap();
        assert_eq!(out, rgb);
        let jpeg = mark(&encode_jpeg(&rgb, 30, 20).unwrap(), ID);
        assert_eq!(jpeg[..4], [0xff, 0xd8, 0xff, 0xe0]);
        for image in [marked, jpeg] {
            assert_eq!(find_mark(&image).as_deref(), Some(ID));
        }
        assert_eq!(find_mark(&png), None);
    }

    #[test]
    fn numbers_that_are_not_numbers_are_refused() {
        assert_eq!(find_mark(b"..Snapich-Edit\0..\\..\\secret12345"), None);
        assert_eq!(find_mark(b"..Snapich-Edit\x000123"), None);
    }

    #[test]
    fn projects_survive_saving_and_notice_changes() {
        let doc = Doc::new(3, 4);
        let file = pack(&doc, b"original", b"image");
        let p = unpack(&file).unwrap();
        assert_eq!((&p.doc, p.original.as_slice()), (&doc, b"original".as_slice()));
        assert!(p.belongs_to(b"image") && !p.belongs_to(b"imagf") && !p.belongs_to(b"image\0"));
        for n in 0..file.len() - 9 {
            assert!(unpack(&file[..n]).is_none(), "cut at {n}");
        }
    }
}
