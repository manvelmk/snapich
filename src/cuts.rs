//! Which parts of a video are kept. Times are in units of 100 nanoseconds of the original video.

use crate::library_model::clock_text;

pub const SECOND: i64 = 10_000_000;
/// The shortest piece that can be made.
const SHORTEST: i64 = SECOND / 10;

/// The pieces of a video that are kept, in order. They never overlap, and there is at least one.
#[derive(Clone, PartialEq, Debug)]
pub struct Cuts {
    pub length: i64,
    pub pieces: Vec<(i64, i64)>,
}

/// What to do when playing has reached a time.
#[derive(PartialEq, Debug)]
pub enum Next {
    Play,
    Jump(i64),
    End,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Edge {
    Start,
    End,
}

impl Cuts {
    pub fn new(length: i64) -> Cuts {
        Cuts { length, pieces: vec![(0, length)] }
    }

    pub fn is_whole(&self) -> bool {
        self.joined() == [(0, self.length)]
    }

    /// How long the result is.
    pub fn kept(&self) -> i64 {
        self.pieces.iter().map(|p| p.1 - p.0).sum()
    }

    /// The pieces, with those that directly follow each other made one.
    pub fn joined(&self) -> Vec<(i64, i64)> {
        let mut all: Vec<(i64, i64)> = Vec::new();
        for &(start, end) in &self.pieces {
            match all.last_mut() {
                Some(last) if last.1 == start => last.1 = end,
                _ => all.push((start, end)),
            }
        }
        all
    }

    pub fn piece_at(&self, t: i64) -> Option<usize> {
        self.pieces.iter().position(|p| p.0 <= t && t < p.1)
    }

    /// Makes two pieces out of the one at `t`. Returns the number of the first.
    pub fn cut(&mut self, t: i64) -> Option<usize> {
        let i = self.piece_at(t)?;
        let (start, end) = self.pieces[i];
        if t - start < SHORTEST || end - t < SHORTEST {
            return None;
        }
        self.pieces[i].1 = t;
        self.pieces.insert(i + 1, (t, end));
        Some(i)
    }

    /// Takes a piece out. The last one stays.
    pub fn remove(&mut self, i: usize) -> bool {
        let can = self.pieces.len() > 1 && i < self.pieces.len();
        if can {
            self.pieces.remove(i);
        }
        can
    }

    /// Moves one end of a piece as near to `t` as its neighbours allow, and returns where it is now.
    pub fn move_edge(&mut self, i: usize, edge: Edge, t: i64) -> i64 {
        let least = if i == 0 { 0 } else { self.pieces[i - 1].1 };
        let most = self.pieces.get(i + 1).map_or(self.length, |p| p.0);
        let p = &mut self.pieces[i];
        match edge {
            Edge::Start => {
                p.0 = t.min(p.1 - SHORTEST).max(least);
                p.0
            }
            Edge::End => {
                p.1 = t.max(p.0 + SHORTEST).min(most);
                p.1
            }
        }
    }

    /// The piece whose start or end "here" means at `t`. In a removed part, that is its neighbour.
    pub fn piece_for(&self, edge: Edge, t: i64) -> Option<usize> {
        match edge {
            Edge::Start => self.pieces.iter().position(|p| p.1 > t),
            Edge::End => self.pieces.iter().rposition(|p| p.0 < t),
        }
    }

    pub fn next(&self, t: i64) -> Next {
        match self.pieces.iter().find(|p| p.1 > t) {
            Some(p) if p.0 <= t => Next::Play,
            Some(p) => Next::Jump(p.0),
            None => Next::End,
        }
    }
}

/// Finds the handle at `x`, given where the pieces begin and end on the screen. Handles are inside
/// their piece, so that two pieces that touch both have theirs. Next to a gap they reach a bit out.
pub fn handle_at(pieces: &[(i32, i32)], x: i32, size: i32) -> Option<(usize, Edge)> {
    for (i, &(left, right)) in pieces.iter().enumerate() {
        let inside = handle_size(left, right, size);
        let before = if i == 0 { i32::MAX } else { left - pieces[i - 1].1 };
        let after = pieces.get(i + 1).map_or(i32::MAX, |p| p.0 - right);
        if x >= left - (size / 2).min(before / 2) && x < left + inside {
            return Some((i, Edge::Start));
        }
        if x >= right - inside && x < right + (size / 2).min(after / 2) {
            return Some((i, Edge::End));
        }
    }
    None
}

/// Handles of short pieces are smaller, so that there is something between them.
pub fn handle_size(left: i32, right: i32, size: i32) -> i32 {
    size.min((right - left) / 3).max(1)
}

/// A time such as 0:07.25.
pub fn time_text(t: i64) -> String {
    let hundredths = t.max(0) / (SECOND / 100);
    format!("{}.{:02}", clock_text(hundredths as u64 / 100), hundredths % 100)
}

#[cfg(test)]
mod tests {
    use super::*;
    const S: i64 = SECOND;

    #[test]
    fn cutting_out_the_middle() {
        let mut c = Cuts::new(10 * S);
        assert!(c.is_whole());
        assert_eq!((c.cut(3 * S), c.cut(6 * S)), (Some(0), Some(1)));
        assert_eq!(c.pieces, [(0, 3 * S), (3 * S, 6 * S), (6 * S, 10 * S)]);
        assert!(c.is_whole() && c.kept() == 10 * S); // cut, but nothing is missing yet
        assert!(c.remove(1));
        assert_eq!((c.kept(), c.is_whole()), (7 * S, false));
        assert_eq!(c.joined(), [(0, 3 * S), (6 * S, 10 * S)]);
        assert_eq!([c.next(S), c.next(3 * S), c.next(7 * S), c.next(10 * S)], [Next::Play, Next::Jump(6 * S), Next::Play, Next::End]);
        assert_eq!((c.piece_at(4 * S), c.piece_at(6 * S)), (None, Some(1)));
        assert_eq!(c.cut(4 * S), None); // there is nothing to cut in a removed part
        assert!(c.remove(0) && !c.remove(0));
    }

    #[test]
    fn cuts_need_some_room() {
        let mut c = Cuts::new(S);
        assert_eq!((c.cut(0), c.cut(S / 20), c.cut(S - 1), c.cut(S)), (None, None, None, None));
        assert_eq!(c.cut(S / 2), Some(0));
        assert_eq!(c.cut(S / 2), None);
    }

    #[test]
    fn ends_stay_between_their_neighbours() {
        let mut c = Cuts { length: 10 * S, pieces: vec![(S, 3 * S), (5 * S, 8 * S)] };
        assert_eq!(c.move_edge(0, Edge::Start, -S), 0);
        assert_eq!(c.move_edge(0, Edge::End, 9 * S), 5 * S);
        assert_eq!(c.move_edge(1, Edge::Start, 0), 5 * S);
        assert_eq!(c.move_edge(1, Edge::Start, 9 * S), 8 * S - SHORTEST);
        assert_eq!(c.move_edge(1, Edge::End, 99 * S), 10 * S);
        assert_eq!(c.move_edge(0, Edge::End, 0), SHORTEST);
    }

    #[test]
    fn here_means_the_nearest_piece() {
        let c = Cuts { length: 10 * S, pieces: vec![(S, 3 * S), (5 * S, 8 * S)] };
        let at = |t: i64| (c.piece_for(Edge::Start, t * S), c.piece_for(Edge::End, t * S));
        assert_eq!([at(0), at(2), at(4), at(6), at(9)], [
            (Some(0), None), (Some(0), Some(0)), (Some(1), Some(0)), (Some(1), Some(1)), (None, Some(1)),
        ]);
    }

    #[test]
    fn handles_are_found() {
        let p = [(10, 100), (100, 200), (300, 309)];
        let at = |x| handle_at(&p, x, 8);
        assert_eq!((at(5), at(6), at(17), at(18)), (None, Some((0, Edge::Start)), Some((0, Edge::Start)), None));
        assert_eq!((at(99), at(100)), (Some((0, Edge::End)), Some((1, Edge::Start))));
        assert_eq!((at(203), at(204)), (Some((1, Edge::End)), None));
        assert_eq!((at(302), at(304), at(306)), (Some((2, Edge::Start)), None, Some((2, Edge::End))));
    }

    #[test]
    fn times_are_readable() {
        assert_eq!([time_text(0), time_text(72_500_000), time_text(3723 * S)], ["0:00.00", "0:07.25", "1:02:03.00"]);
    }
}
