//! Writing the pieces of a video that are kept to a new video, and small pictures for the timeline.

use crate::mf::{Mf, VideoReader, VideoWriter, SECOND};
use crate::mixer::RATE;
use crate::{output, pixels};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use windows::core::{Error, Result};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

/// Shared with the thread that writes.
#[derive(Default)]
pub struct Progress {
    pub percent: AtomicU32,
    pub cancel: AtomicBool,
}

/// Writes the pieces one after the other. The result appears under its name once it is complete.
/// Must run on a thread of its own. None if it was cancelled.
pub fn save(from: &Path, name: &str, pieces: &[(i64, i64)], progress: &Progress) -> Result<Option<PathBuf>> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let dir = from.parent().unwrap_or(Path::new(""));
    let part = output::free_path(dir, name, "part");
    let result = write(from, &part, pieces, progress).and_then(|done| {
        if !done {
            return Ok(None);
        }
        let to = output::free_path(dir, name, "mp4");
        std::fs::rename(&part, &to).map_err(|e| Error::new(E_FAIL, e.to_string()))?;
        Ok(Some(to))
    });
    if !matches!(result, Ok(Some(_))) {
        let _ = std::fs::remove_file(&part);
    }
    result
}

fn frames(time: i64) -> i64 {
    (time * RATE + SECOND / 2).div_euclid(SECOND)
}

fn write(from: &Path, to: &Path, pieces: &[(i64, i64)], progress: &Progress) -> Result<bool> {
    let mf = Mf::start()?;
    let mut reader = VideoReader::open(&mf, from, true)?;
    let writer = VideoWriter::new(&mf, to, reader.size, reader.fps, reader.has_sound, false)?;
    let total = pieces.iter().map(|p| p.1 - p.0).sum::<i64>().max(1);
    let mut before = 0; // the length of the pieces that are done
    let mut heard = 0; // frames of sound written so far
    for &(start, end) in pieces {
        reader.seek(start)?;
        // The picture that is on the screen until the next one is known.
        let (mut shown, mut next) = (Vec::new(), Vec::new());
        let mut since = None;
        let (mut seen, mut listened) = (Some(start), reader.has_sound.then_some(start));
        while seen.is_some() || listened.is_some() {
            if progress.cancel.load(Relaxed) {
                return Ok(false);
            }
            // Whichever is behind goes on, so that both are stored next to each other.
            if seen.is_some_and(|v| listened.is_none_or(|a| v <= a)) {
                let time = reader.picture(&mut next)?;
                let until = time.unwrap_or(end).min(end);
                // One from before the start only matters if it is still there at the start.
                if let Some(at) = since.map(|t: i64| t.max(start)).filter(|at| until > *at) {
                    writer.write(&shown, before + at - start, until - at)?;
                }
                std::mem::swap(&mut shown, &mut next);
                since = time;
                seen = time.filter(|t| *t < end).map(|t| t.max(start));
                let done = before + seen.unwrap_or(end) - start;
                progress.percent.store((done * 100 / total) as u32, Relaxed);
            } else {
                let sound = reader.sound()?;
                let offset = frames(before) - frames(start);
                let (first, last) = (frames(before), frames(before + end - start));
                if let Some((time, mut sound)) = sound.filter(|s| s.0 < end) {
                    // Times are rounded, so a difference of a millisecond means that there is none.
                    let mut at = frames(time) + offset;
                    if (at - heard).abs() <= RATE / 1000 {
                        at = heard;
                    }
                    let skip = ((heard - at).max(0) as usize * 2).min(sound.len());
                    sound.drain(..skip);
                    at += skip as i64 / 2;
                    sound.truncate((last - at).max(0) as usize * 2);
                    soften(&mut sound, at, first, last);
                    if !sound.is_empty() {
                        silence(&writer, &mut heard, at)?;
                        writer.write_sound(at, &sound)?;
                        heard = at + sound.len() as i64 / 2;
                    }
                    listened = Some(time.max(start)).filter(|_| heard < last);
                } else {
                    silence(&writer, &mut heard, last)?;
                    listened = None;
                }
            }
        }
        before += end - start;
    }
    writer.finish()?;
    Ok(true)
}

/// Fills up the sound track, which must not have holes.
fn silence(writer: &VideoWriter, heard: &mut i64, until: i64) -> Result<()> {
    while *heard < until {
        let n = (until - *heard).min(RATE / 10);
        writer.write_sound(*heard, &vec![0; n as usize * 2])?;
        *heard += n;
    }
    Ok(())
}

/// Fades the sound in and out over 5 milliseconds where a piece begins and ends, which would
/// click otherwise.
fn soften(sound: &mut [i16], at: i64, first: i64, last: i64) {
    let fade = RATE / 200;
    for (i, frame) in sound.chunks_mut(2).enumerate() {
        let near = (at + i as i64 - first).min(last - 1 - (at + i as i64));
        if near < fade {
            frame.iter_mut().for_each(|v| *v = (*v as i64 * near.max(0) / fade) as i16);
        }
    }
}

/// 0x00RRGGBB pixels with their width and height.
pub type Small = (Vec<u32>, i32, i32);

/// Finds `count` small pictures, spread over the video. Stops when `show` returns false.
pub fn strip(path: &Path, length: i64, count: i64, room: (i32, i32), show: impl Fn(u32, i64, Small) -> bool) -> Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let mf = Mf::start()?;
    let mut reader = VideoReader::open(&mf, path, false)?;
    let step = SECOND / reader.fps as i64;
    let mut picture = Vec::new();
    for i in 0..count {
        let time = length * (2 * i + 1) / (2 * count);
        reader.seek(time)?;
        for _ in 0..120 {
            match reader.picture(&mut picture)? {
                Some(t) if t + step <= time => {}
                _ => break,
            }
        }
        if picture.is_empty() {
            continue;
        }
        let (w, h) = (reader.size.0 as usize, reader.size.1 as usize);
        if !show(reader.fps, time, pixels::shrink_nv12(&picture, w, h, room)) {
            break;
        }
    }
    Ok(())
}
