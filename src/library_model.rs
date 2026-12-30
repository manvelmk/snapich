//! The parts of the captures library that do not depend on Windows.

use std::collections::HashMap;
use std::hash::Hash;
use std::io::{Read, Seek, SeekFrom};

/// True if every word of the search is somewhere in the name, ignoring case.
pub fn matches(name: &str, search: &str) -> bool {
    let name = name.to_lowercase();
    search.to_lowercase().split_whitespace().all(|word| name.contains(word))
}

/// The largest size with the same proportions that fits, never larger than the original.
pub fn fit(w: u32, h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    if w <= max_w && h <= max_h {
        return (w, h);
    }
    let scale = (max_w as f64 / w as f64).min(max_h as f64 / h as f64);
    let side = |v: u32, max: u32| ((v as f64 * scale).round() as u32).clamp(1, max);
    (side(w, max_w), side(h, max_h))
}

/// Tidies a new file name typed by the user, without its extension, or says what is wrong with it.
pub fn check_name(typed: &str) -> Result<String, String> {
    // Windows drops trailing dots and spaces itself, which would make the name differ from ours.
    let name = typed.trim().trim_end_matches(['.', ' ']);
    if name.is_empty() {
        return Err("The name can't be empty.".into());
    }
    if name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']) || name.contains(char::is_control) {
        return Err("A name can't contain any of these: \\ / : * ? \" < > |".into());
    }
    let device = name.split('.').next().unwrap().trim_end().to_uppercase();
    let numbered = |prefix| {
        device.strip_prefix(prefix).is_some_and(|n: &str| n.len() == 1 && n.as_bytes()[0].is_ascii_digit())
    };
    if ["CON", "PRN", "AUX", "NUL"].contains(&device.as_str()) || numbered("COM") || numbered("LPT") {
        return Err(format!("Windows reserves the name {device}."));
    }
    if name.encode_utf16().count() > 200 {
        return Err("That name is too long.".into());
    }
    Ok(name.into())
}

/// A file name that starts with the title of a window, or with the program's name if there is no title.
pub fn capture_name(title: &str, time: &str) -> String {
    const LONGEST: usize = 60;
    // Browsers put invisible characters in their titles, which would make files hard to find.
    let invisible = |c| matches!(c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{fffd}');
    let forbidden = |c: char| c.is_control() || "\\/:*?\"<>|".contains(c);
    let title: String =
        title.chars().filter(|&c| !invisible(c)).map(|c| if forbidden(c) { ' ' } else { c }).collect();
    let mut name = String::new();
    for word in title.split_whitespace() {
        let room = LONGEST.saturating_sub(name.chars().count() + 1);
        if word.chars().count() > room {
            if name.is_empty() {
                name = word.chars().take(LONGEST).collect();
            }
            break;
        }
        if !name.is_empty() {
            name.push(' ');
        }
        name.push_str(word);
    }
    // What is left of a separator after shortening, as in "Report -".
    let name = name.trim_matches([' ', '-', '.', '|', '\u{2013}', '\u{2014}']);
    let named = format!("{name} {time}");
    match check_name(&named) {
        Ok(_) if !name.is_empty() => named,
        _ => format!("Snapich {time}"), // no title, or a name that Windows reserves
    }
}

/// Builds the clipboard block that lets files be pasted into folders and mail (CF_HDROP).
pub fn file_drop(paths: &[String]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&20u32.to_le_bytes()); // where the list starts
    out.extend_from_slice(&[0; 12]); // drop position, not used for the clipboard
    out.extend_from_slice(&1u32.to_le_bytes()); // names are UTF-16
    for path in paths {
        for unit in path.encode_utf16().chain([0]) {
            out.extend_from_slice(&unit.to_le_bytes());
        }
    }
    out.extend_from_slice(&[0, 0]);
    out
}

/// The length of an MP4 file in seconds.
pub fn mp4_seconds(file: &mut (impl Read + Seek)) -> Option<f64> {
    // The file is a row of boxes, each with a size and a name. "moov" describes the video, and
    // begins with "mvhd", which has the length.
    let mut header = [0; 16];
    let mut at = 0u64;
    for _ in 0..1000 {
        file.seek(SeekFrom::Start(at)).ok()?;
        file.read_exact(&mut header[..8]).ok()?;
        let mut size = u32::from_be_bytes(header[..4].try_into().unwrap()) as u64;
        if &header[4..8] == b"moov" {
            at += 8;
            continue; // look inside
        }
        if &header[4..8] == b"mvhd" {
            let mut b = [0; 32];
            file.read_exact(&mut b).ok()?;
            let u32_at = |i: usize| u32::from_be_bytes(b[i..i + 4].try_into().unwrap()) as f64;
            let (scale, length) = match b[0] {
                0 => (u32_at(12), u32_at(16)),
                _ => (u32_at(20), u32_at(24) * 4294967296.0 + u32_at(28)),
            };
            return (scale > 0.0).then_some(length / scale);
        }
        if size == 1 {
            file.read_exact(&mut header[8..]).ok()?;
            size = u64::from_be_bytes(header[8..].try_into().unwrap());
        }
        at = at.checked_add(size.max(8))?;
    }
    None
}

/// A length such as 0:07 or 1:02:03.
pub fn clock_text(seconds: u64) -> String {
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if h == 0 { format!("{m}:{s:02}") } else { format!("{h}:{m:02}:{s:02}") }
}

/// Hands out a limited number of numbered places, reusing the one not looked at for longest.
/// Places start at 1.
pub struct Slots<K> {
    places: HashMap<K, (usize, u64)>,
    limit: usize,
    clock: u64,
}

impl<K: Hash + Eq + Clone> Slots<K> {
    pub fn new(limit: usize) -> Self {
        Slots { places: HashMap::new(), limit, clock: 0 }
    }
    pub fn get(&mut self, key: &K) -> Option<usize> {
        self.clock += 1;
        let place = self.places.get_mut(key)?;
        place.1 = self.clock;
        Some(place.0)
    }
    pub fn insert(&mut self, key: K) -> usize {
        if let Some(slot) = self.get(&key) {
            return slot;
        }
        let slot = if self.places.len() < self.limit {
            self.places.len() + 1
        } else {
            let oldest = self.places.iter().min_by_key(|(_, p)| p.1).map(|(k, _)| k.clone()).unwrap();
            self.places.remove(&oldest).unwrap().0
        };
        self.places.insert(key, (slot, self.clock));
        slot
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_needs_every_word_in_any_order() {
        assert!(matches("Snapich 2026-12-30 05-11", "12-30 snap"));
        assert!(!matches("Snapich 2026-12-30 05-11", "12-30 login"));
        assert!(matches("Écran", "éCR"));
        assert!(matches("anything", "  "));
    }

    #[test]
    fn fit_keeps_proportions() {
        assert_eq!(fit(5120, 1600, 200, 130), (200, 63));
        assert_eq!(fit(100, 1000, 200, 130), (13, 130));
        assert_eq!(fit(20, 10, 200, 130), (20, 10));
        assert_eq!(fit(100_000, 1, 200, 130), (200, 1));
    }

    #[test]
    fn names_are_checked() {
        assert_eq!(check_name("  Login page. ").unwrap(), "Login page");
        assert_eq!(check_name("v1.2 console").unwrap(), "v1.2 console");
        for bad in ["", " . ", "a/b", "what?", "con", "COM1.old", "nul .x", "tab\tname"] {
            assert!(check_name(bad).is_err(), "{bad:?}");
        }
        assert!(check_name("COM10").is_ok() && check_name("Comet").is_ok());
        assert!(check_name(&"x".repeat(201)).is_err());
    }

    #[test]
    fn captures_are_named_after_windows() {
        let name = |title: &str| capture_name(title, "T");
        assert_eq!(name("Inbox (3) - Mail"), "Inbox (3) - Mail T");
        assert_eq!(name("a/b: \"c\"\t<d>|e?*"), "a b c d e T");
        assert_eq!(name("News - Microsoft\u{200b} Edge"), "News - Microsoft Edge T");
        for empty in ["", "  ", "???", " - ", "\u{200e}"] {
            assert_eq!(name(empty), "Snapich T");
        }
        let long = "A very long page title that goes on and on for some time - and on - Browser";
        assert_eq!(name(long), "A very long page title that goes on and on for some time T");
        assert_eq!(name(&"é".repeat(300)), format!("{} T", "é".repeat(60)));
        for title in [long, "CON", "nul.txt", "C:\\Users\\me\\notes.txt - Editor", "..."] {
            let name = capture_name(title, "2026-12-30 05-11-12");
            assert_eq!(check_name(&name).unwrap(), name);
        }
        assert_eq!(name("nul.txt"), "Snapich T");
    }

    #[test]
    fn file_drop_layout() {
        let d = file_drop(&["A".into(), "B".into()]);
        assert_eq!(d.len(), 20 + 2 * 5);
        assert_eq!(&d[20..], [b'A', 0, 0, 0, b'B', 0, 0, 0, 0, 0]);
        assert_eq!(d[0], 20);
        assert_eq!(d[16], 1);
    }

    #[test]
    fn video_lengths_are_read() {
        let part = |name: &[u8], content: &[u8]| {
            [&(content.len() as u32 + 8).to_be_bytes(), name, content].concat()
        };
        let mut mvhd = vec![0; 100];
        mvhd[12..16].copy_from_slice(&600u32.to_be_bytes());
        mvhd[16..20].copy_from_slice(&4500u32.to_be_bytes());
        let moov = part(b"moov", &part(b"mvhd", &mvhd));
        let mut long = vec![0; 100];
        long[0] = 1;
        long[20..24].copy_from_slice(&10u32.to_be_bytes());
        long[28..32].copy_from_slice(&75u32.to_be_bytes());
        let big = [&[0, 0, 0, 1], b"mdat".as_slice(), &21u64.to_be_bytes(), b"video"].concat();
        for file in [
            [part(b"ftyp", b"mp42"), part(b"mdat", b"video"), moov].concat(),
            [part(b"ftyp", b"mp42"), big, part(b"moov", &part(b"mvhd", &long))].concat(),
        ] {
            let read = |f: &[u8]| mp4_seconds(&mut std::io::Cursor::new(f));
            assert_eq!(read(&file), Some(7.5));
            assert_eq!(read(&file[..40]), None);
        }
        assert_eq!(mp4_seconds(&mut std::io::Cursor::new([0; 500])), None);
        assert_eq!([clock_text(7), clock_text(3723)], ["0:07", "1:02:03"]);
    }

    #[test]
    fn slots_reuse_the_least_recently_seen() {
        let mut s = Slots::new(2);
        assert_eq!((s.insert("a"), s.insert("b")), (1, 2));
        assert_eq!(s.get(&"a"), Some(1));
        assert_eq!(s.insert("c"), 2); // b was seen longest ago
        assert_eq!((s.get(&"b"), s.get(&"a"), s.insert("c")), (None, Some(1), 2));
    }
}
