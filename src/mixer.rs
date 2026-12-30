//! Lines up sound from several sources with the video and mixes it into one track.
//!
//! Each piece of sound says when it was heard. The clock in a sound card never runs at exactly
//! the computer's speed, and nothing arrives at all while the computer is silent, so sound is
//! placed by its time rather than simply strung together.

use std::collections::VecDeque;

/// Samples per second. One "frame" is a left and a right sample.
pub const RATE: i64 = 48_000;
/// Sound this close to where it was expected follows on without a break: times jitter a little.
const JITTER: i64 = RATE / 50;
/// Beyond this the difference is worked off one frame at a time, which cannot be heard.
const DRIFT: i64 = RATE / 500;

type Frame = [f32; 2];

#[derive(Default)]
struct Track {
    /// Where the first waiting frame belongs, counted from the start of the recording.
    start: i64,
    waiting: VecDeque<Frame>,
}

#[derive(Default)]
pub struct Mixer {
    tracks: [Track; 2],
    /// How much has been mixed.
    done: i64,
}

impl Mixer {
    /// Adds sound that belongs at frame `at`. Parts outside `from..to` are left out: they were
    /// heard before or during a pause.
    pub fn add(&mut self, track: usize, mut at: i64, mut sound: &[Frame], from: i64, to: i64) {
        if at < from {
            sound = &sound[sound.len().min((from - at) as usize)..];
            at = from;
        }
        sound = &sound[..sound.len().min((to - at).max(0) as usize)];
        if sound.is_empty() {
            return;
        }
        let done = self.done;
        let t = &mut self.tracks[track];
        if t.waiting.is_empty() {
            t.start = t.start.max(done);
        }
        let end = t.start + t.waiting.len() as i64;
        let ahead = at - end;
        if ahead > JITTER {
            // Silence in between.
            t.waiting.extend(std::iter::repeat_n([0.0; 2], ahead as usize));
        } else if ahead < -JITTER {
            // Already have sound for that time, or it comes too late.
            sound = &sound[sound.len().min(-ahead as usize)..];
        } else if ahead > DRIFT {
            t.waiting.push_back(sound[0]);
        } else if ahead < -DRIFT {
            sound = &sound[1..];
        }
        t.waiting.extend(sound);
    }

    /// Mixes everything up to frame `to`, as 16 bit samples. Also returns where it starts.
    pub fn mix(&mut self, to: i64) -> (i64, Vec<i16>) {
        let from = self.done;
        let len = (to - from).max(0) as usize;
        let mut sum = vec![[0f32; 2]; len];
        for t in &mut self.tracks {
            let skip = ((t.start - from).max(0) as usize).min(len);
            let n = t.waiting.len().min(len - skip);
            for (s, f) in sum[skip..].iter_mut().zip(t.waiting.drain(..n)) {
                s[0] += f[0];
                s[1] += f[1];
            }
            t.start += n as i64;
        }
        self.done = from + len as i64;
        let to_16_bit = |v: f32| (v.clamp(-1.0, 1.0) * 32767.0) as i16;
        (from, sum.iter().flat_map(|f| f.map(to_16_bit)).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const ALL: (i64, i64) = (0, i64::MAX);

    fn left(mix: Vec<i16>) -> Vec<i16> {
        mix.chunks(2).map(|f| f[0]).collect()
    }
    /// The first and last loud frame.
    fn loud(sound: &[i16]) -> (usize, usize) {
        let is_loud = |v: &i16| v.abs() > 1000;
        (sound.iter().position(is_loud).unwrap(), sound.iter().rposition(is_loud).unwrap())
    }

    #[test]
    fn sound_lands_at_its_time_with_silence_around() {
        let mut m = Mixer::default();
        m.add(0, 5000, &[[0.5; 2]; 100], ALL.0, ALL.1);
        m.add(0, 9000, &[[0.5; 2]; 100], ALL.0, ALL.1);
        let first = left(m.mix(6000).1);
        assert_eq!(first.len(), 6000);
        assert_eq!(loud(&first), (5000, 5099));
        let (from, second) = m.mix(12000);
        assert_eq!((from, loud(&left(second))), (6000, (3000, 3099)));
        // After that, silence for as long as nothing plays.
        assert!(m.mix(20000).1.iter().all(|v| *v == 0));
        m.add(0, 25000, &[[0.5; 2]; 10], ALL.0, ALL.1);
        assert_eq!(loud(&left(m.mix(30000).1)), (5000, 5009));
    }

    #[test]
    fn tracks_are_added_without_wrapping_around() {
        let mut m = Mixer::default();
        m.add(0, 0, &[[0.25, -0.75]; 10], ALL.0, ALL.1);
        m.add(1, 0, &[[0.25, -0.75]; 5], ALL.0, ALL.1);
        let (_, s) = m.mix(10);
        assert_eq!(s[..2], [16383, -32767]);
        assert_eq!(s[18..], [8191, -24575]);
    }

    #[test]
    fn sound_from_a_pause_is_left_out() {
        let mut m = Mixer::default();
        m.add(0, 0, &[[0.5; 2]; 1000], 0, 600); // paused at 600
        m.add(0, 0, &[[0.9; 2]; 1000], 600, i64::MAX); // resumed: begins inside the pause
        let s = left(m.mix(1000).1);
        assert_eq!((s[599], s[600], s[999]), (16383, 29490, 29490));
    }

    #[test]
    fn jitter_leaves_no_gaps_and_a_wrong_clock_is_followed() {
        // Packets of 480 frames whose times wobble, from a card that runs 0.1% slow: a tenth
        // of a percent more time passes than there is sound for.
        let mut m = Mixer::default();
        let packets = 6000;
        let mut out = Vec::new();
        for i in 0..packets {
            let wobble = [0, 40, -40][i as usize % 3];
            let at = i * 480 + i * 480 / 1000 + wobble;
            m.add(0, at.max(0), &[[0.5; 2]; 480], ALL.0, ALL.1);
            out.extend(left(m.mix(at - 2000).1));
        }
        assert!(out[200..].iter().all(|v| *v == 16383), "a gap");
        let t = &m.tracks[0];
        let (end, wanted) = (t.start + t.waiting.len() as i64, packets * 480 + packets * 480 / 1000);
        assert!((end - wanted).abs() <= DRIFT + 50, "{end} instead of {wanted}");
    }

    #[test]
    fn late_sound_is_dropped_instead_of_shifted() {
        let mut m = Mixer::default();
        m.mix(10_000);
        m.add(0, 2000, &[[0.5; 2]; 480], ALL.0, ALL.1);
        m.add(0, 9900, &[[0.5; 2]; 4800], ALL.0, ALL.1);
        let s = left(m.mix(20_000).1);
        assert!(s.iter().filter(|v| **v != 0).count() <= 4800);
        assert_eq!(s[0], 16383);
    }
}
