//! What the user can change, and how it is stored. The file is plain `key=value` lines.

use crate::webcam_model::Place;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Png,
    Jpeg,
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Format::Png => "png",
            Format::Jpeg => "jpg",
        }
    }
}

pub const SHIFT: u8 = 1;
pub const CTRL: u8 = 2;
pub const ALT: u8 = 4;

/// A key plus modifiers, packed the way the Windows hotkey control reports it. Zero means none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hotkey(pub u16);

impl Hotkey {
    pub const NONE: Hotkey = Hotkey(0);
    pub const fn new(modifiers: u8, key: u8) -> Hotkey {
        Hotkey((modifiers as u16) << 8 | key as u16)
    }
    pub fn key(self) -> u8 {
        self.0 as u8
    }
    pub fn modifiers(self) -> u8 {
        (self.0 >> 8) as u8 & (SHIFT | CTRL | ALT)
    }
    pub fn is_none(self) -> bool {
        self.key() == 0
    }
    /// A bare letter would make that letter impossible to type anywhere, so only function
    /// keys and Print Screen may stand alone, and Shift does not count as enough.
    pub fn is_safe(self) -> bool {
        self.is_none()
            || self.modifiers() & (CTRL | ALT) != 0
            || matches!(self.key(), 0x70..=0x87 | 0x2c)
    }
    /// `key_name` supplies names for keys not covered here.
    pub fn name(self, key_name: impl Fn(u8) -> String) -> String {
        if self.is_none() {
            return "none".into();
        }
        let mut s = String::new();
        for (bit, name) in [(CTRL, "Ctrl+"), (SHIFT, "Shift+"), (ALT, "Alt+")] {
            if self.modifiers() & bit != 0 {
                s.push_str(name);
            }
        }
        match self.key() {
            k @ (b'A'..=b'Z' | b'0'..=b'9') => s.push(k as char),
            k @ 0x70..=0x87 => s.push_str(&format!("F{}", k - 0x6f)),
            0x2c => s.push_str("Print Screen"),
            k => s.push_str(&key_name(k)),
        }
        s
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub select: Hotkey,
    pub full_screen: Hotkey,
    /// Empty means the default, Pictures\Snapich.
    pub folder: String,
    pub format: Format,
    /// Frames per second for video.
    pub fps: u32,
    /// Whether recordings have the computer's sound and the microphone.
    pub sound: [bool; 2],
    pub webcam: bool,
    /// The name of the camera. Empty means the first one.
    pub camera: String,
    pub webcam_place: Place,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            select: Hotkey::new(CTRL | ALT, b'S'),
            full_screen: Hotkey::NONE,
            folder: String::new(),
            format: Format::Png,
            fps: 30,
            sound: [true, false],
            webcam: false,
            camera: String::new(),
            webcam_place: Place::default(),
        }
    }
}

impl Settings {
    /// Unknown or damaged lines keep their default, so a bad file never stops the app.
    pub fn parse(text: &str) -> Settings {
        let mut s = Settings::default();
        for (key, value) in text.lines().filter_map(|l| l.split_once('=')) {
            let hotkey = value.trim().parse().map(Hotkey).ok().filter(|h| h.is_safe());
            match key.trim() {
                "select_hotkey" => s.select = hotkey.unwrap_or(s.select),
                "full_screen_hotkey" => s.full_screen = hotkey.unwrap_or(s.full_screen),
                "folder" => s.folder = value.trim().into(),
                "format" if value.trim() == "jpg" => s.format = Format::Jpeg,
                "sound" => s.sound[0] = value.trim() != "0",
                "microphone" => s.sound[1] = value.trim() == "1",
                "webcam" => s.webcam = value.trim() == "1",
                "camera" => s.camera = value.trim().into(),
                "webcam_place" => s.webcam_place = Place::parse(value).unwrap_or(s.webcam_place),
                "fps" if value.trim() == "60" => s.fps = 60,
                _ => {}
            }
        }
        s
    }
    pub fn to_text(&self) -> String {
        format!(
            "select_hotkey={}\r\nfull_screen_hotkey={}\r\nfolder={}\r\nformat={}\r\nfps={}\r\nsound={}\r\nmicrophone={}\r\nwebcam={}\r\ncamera={}\r\nwebcam_place={}\r\n",
            self.select.0,
            self.full_screen.0,
            self.folder,
            self.format.extension(),
            self.fps,
            self.sound[0] as u8,
            self.sound[1] as u8,
            self.webcam as u8,
            self.camera,
            self.webcam_place.to_text()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip() {
        let s = Settings {
            select: Hotkey::new(0, 0x2c),
            full_screen: Hotkey::new(CTRL | SHIFT, b'F'),
            folder: "D:\\Shots = mine".into(),
            format: Format::Jpeg,
            fps: 60,
            sound: [false, true],
            webcam: true,
            camera: "HD Webcam (04f2:b6d9)".into(),
            webcam_place: Place { x: 0, y: 1000, size: 400, round: false },
        };
        assert_eq!(Settings::parse(&s.to_text()), s);
        assert_eq!(Settings::parse(&Settings::default().to_text()), Settings::default());
    }

    #[test]
    fn damaged_settings_fall_back_to_defaults() {
        let unsafe_key = b'S' as u16;
        let text = format!("junk\nselect_hotkey={unsafe_key}\nfull_screen_hotkey=x\nformat=bmp\nfps=7\nmicrophone=yes\nwebcam=on\nwebcam_place=9");
        assert_eq!(Settings::parse(&text), Settings::default());
    }

    #[test]
    fn hotkeys_are_named_and_checked() {
        let name = |h: Hotkey| h.name(|k| format!("key {k}"));
        assert_eq!(name(Hotkey::new(CTRL | ALT, b'S')), "Ctrl+Alt+S");
        assert_eq!(name(Hotkey::new(SHIFT, 0x7b)), "Shift+F12");
        assert_eq!(name(Hotkey::new(0, 0x2c)), "Print Screen");
        assert!(!Hotkey::new(0, b'S').is_safe());
        assert!(!Hotkey::new(SHIFT, b'S').is_safe());
        assert!(Hotkey::new(0, 0x70).is_safe());
    }
}
