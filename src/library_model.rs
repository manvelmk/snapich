//! The parts of the captures library that do not depend on Windows.

use std::collections::HashMap;
use std::hash::Hash;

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
    fn file_drop_layout() {
        let d = file_drop(&["A".into(), "B".into()]);
        assert_eq!(d.len(), 20 + 2 * 5);
        assert_eq!(&d[20..], [b'A', 0, 0, 0, b'B', 0, 0, 0, 0, 0]);
        assert_eq!(d[0], 20);
        assert_eq!(d[16], 1);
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
