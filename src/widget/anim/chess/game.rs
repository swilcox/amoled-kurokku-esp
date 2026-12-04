//! The "Opera Game": Paul Morphy (White) against the Duke of Brunswick and
//! Count Isouard, played in their box at the Paris Opera in 1858. Pure.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Pawn,
    Knight,
    Bishop,
    Rook,
    Queen,
    King,
}

impl Kind {
    pub const ALL: [Kind; 6] = [Kind::Pawn, Kind::Knight, Kind::Bishop, Kind::Rook, Kind::Queen, Kind::King];

    pub fn index(self) -> usize {
        self as usize
    }
}

/// A square: rank * 8 + file, a1 = 0, h8 = 63.
pub type Square = u8;

pub fn file(s: Square) -> u8 {
    s % 8
}

pub fn rank(s: Square) -> u8 {
    s / 8
}

/// Parse "e4" into a square.
pub const fn sq(name: &str) -> Square {
    let b = name.as_bytes();
    (b[1] - b'1') * 8 + (b[0] - b'a')
}

/// One half-move: from and to, the rook's hop when castling, how it's
/// written, and an optional annotation shown in place of the plain words.
#[derive(Clone, Copy, Debug)]
pub struct Ply {
    pub from: Square,
    pub to: Square,
    pub rook: Option<(Square, Square)>,
    pub san: &'static str,
    pub note: Option<&'static str>,
}

const fn ply(from: &str, to: &str, san: &'static str) -> Ply {
    Ply { from: sq(from), to: sq(to), rook: None, san, note: None }
}

const fn castle(king: (&str, &str), rook: (&str, &str), san: &'static str) -> Ply {
    Ply { from: sq(king.0), to: sq(king.1), rook: Some((sq(rook.0), sq(rook.1))), san, note: None }
}

impl Ply {
    const fn note(self, note: &'static str) -> Ply {
        Ply { note: Some(note), ..self }
    }
}

/// The game being replayed: shown before the first move and after the last.
pub const TITLE: &str = "The Opera Game";
pub const EVENT: &str = "Morphy - Paris, 1858";
pub const RESULT: &str = "White wins in 17 moves";

pub const PLIES: [Ply; 33] = [
    ply("e2", "e4", "e4"),
    ply("e7", "e5", "e5"),
    ply("g1", "f3", "Nf3"),
    ply("d7", "d6", "d6"),
    ply("d2", "d4", "d4"),
    ply("c8", "g4", "Bg4"),
    ply("d4", "e5", "dxe5"),
    ply("g4", "f3", "Bxf3"),
    ply("d1", "f3", "Qxf3"),
    ply("d6", "e5", "dxe5"),
    ply("f1", "c4", "Bc4"),
    ply("g8", "f6", "Nf6"),
    ply("f3", "b3", "Qb3"),
    ply("d8", "e7", "Qe7"),
    ply("b1", "c3", "Nc3"),
    ply("c7", "c6", "c6"),
    ply("c1", "g5", "Bg5"),
    ply("b7", "b5", "b5"),
    ply("c3", "b5", "Nxb5").note("Knight sacrifice!"),
    ply("c6", "b5", "cxb5"),
    ply("c4", "b5", "Bxb5+"),
    ply("b8", "d7", "Nbd7"),
    castle(("e1", "c1"), ("a1", "d1"), "O-O-O"),
    ply("a8", "d8", "Rd8"),
    ply("d1", "d7", "Rxd7").note("Rook sacrifice!"),
    ply("d8", "d7", "Rxd7"),
    ply("h1", "d1", "Rd1"),
    ply("e7", "e6", "Qe6"),
    ply("b5", "d7", "Bxd7+"),
    ply("f6", "d7", "Nxd7"),
    ply("b3", "b8", "Qb8+").note("Queen sacrifice! Check!"),
    ply("d7", "b8", "Nxb8"),
    ply("d1", "d8", "Rd8#"),
];

/// Move number and who moved, written the usual way: "12." or "12…".
pub fn move_label(ply: usize) -> String {
    let n = ply / 2 + 1;
    if ply % 2 == 0 {
        format!("{n}. {}", PLIES[ply].san)
    } else {
        format!("{n}… {}", PLIES[ply].san)
    }
}

/// A chessman, tracked by index so each can be animated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Man {
    pub kind: Kind,
    pub white: bool,
    pub square: Square,
    pub alive: bool,
}

pub const MEN: usize = 32;

/// Every man and where it stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Position {
    pub men: [Man; MEN],
}

/// What a ply did, by man index. `en_passant` marks a capture of a pawn
/// that wasn't on the `to` square; `promoted` is what a pawn became.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Played {
    pub mover: usize,
    pub captured: Option<usize>,
    pub rook: Option<usize>,
    pub en_passant: bool,
    pub promoted: Option<Kind>,
}

/// The piece a move promotes to, from its notation: "e8=Q" → Queen.
pub fn promotion(san: &str) -> Option<Kind> {
    let (_, rest) = san.split_once('=')?;
    match rest.chars().next()? {
        'Q' => Some(Kind::Queen),
        'R' => Some(Kind::Rook),
        'B' => Some(Kind::Bishop),
        'N' => Some(Kind::Knight),
        _ => None,
    }
}

impl Position {
    pub fn start() -> Self {
        use Kind::*;
        const BACK: [Kind; 8] = [Rook, Knight, Bishop, Queen, King, Bishop, Knight, Rook];
        let mut men = [Man { kind: Pawn, white: true, square: 0, alive: true }; MEN];
        for f in 0..8u8 {
            let i = f as usize;
            men[i] = Man { kind: BACK[i], white: true, square: f, alive: true };
            men[8 + i] = Man { kind: Pawn, white: true, square: 8 + f, alive: true };
            men[16 + i] = Man { kind: Pawn, white: false, square: 48 + f, alive: true };
            men[24 + i] = Man { kind: BACK[i], white: false, square: 56 + f, alive: true };
        }
        Self { men }
    }

    /// The live man on square `s`.
    pub fn at(&self, s: Square) -> Option<usize> {
        self.men.iter().position(|m| m.alive && m.square == s)
    }

    /// Play `p`. Panics if there's nothing to move. A pawn moving
    /// diagonally onto an empty square takes en passant: the pawn beside it.
    pub fn play(&mut self, p: &Ply) -> Played {
        let mover = self.at(p.from).expect("no man on the from square");
        let mut captured = self.at(p.to);
        let en_passant =
            captured.is_none() && self.men[mover].kind == Kind::Pawn && file(p.from) != file(p.to);
        if en_passant {
            let beside = rank(p.from) * 8 + file(p.to);
            captured = Some(self.at(beside).expect("nothing to take en passant"));
        }
        if let Some(c) = captured {
            self.men[c].alive = false;
        }
        self.men[mover].square = p.to;
        let promoted = promotion(p.san);
        if let Some(k) = promoted {
            assert_eq!(self.men[mover].kind, Kind::Pawn, "only pawns promote");
            self.men[mover].kind = k;
        }
        let rook = p.rook.map(|(from, to)| {
            let r = self.at(from).expect("no rook to castle with");
            self.men[r].square = to;
            r
        });
        Played { mover, captured, rook, en_passant, promoted }
    }

    /// The position after the first `n` plies.
    pub fn after(n: usize) -> Self {
        let mut pos = Self::start();
        for p in &PLIES[..n] {
            pos.play(p);
        }
        pos
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_game_replays_legally_enough() {
        let mut pos = Position::start();
        for (i, p) in PLIES.iter().enumerate() {
            let before = pos.clone();
            let played = pos.play(p);
            let mover = before.men[played.mover];
            assert_eq!(mover.white, i % 2 == 0, "ply {i}: wrong side moved");
            if let Some(c) = played.captured {
                assert_ne!(before.men[c].white, mover.white, "ply {i}: captured own man");
                assert!(p.san.contains('x'), "ply {i}: capture not written as one");
            } else {
                assert!(!p.san.contains('x'), "ply {i}: capture with nothing taken");
            }
            let letter = match mover.kind {
                Kind::Pawn => None,
                Kind::Knight => Some('N'),
                Kind::Bishop => Some('B'),
                Kind::Rook => Some('R'),
                Kind::Queen => Some('Q'),
                Kind::King => Some('O'),
            };
            assert_eq!(p.san.chars().next().filter(char::is_ascii_uppercase), letter, "ply {i}: {}", p.san);
        }
        // The final position: rook mates on d8.
        let mate = |s: &str| pos.men[pos.at(sq(s)).unwrap()];
        assert_eq!((mate("d8").kind, mate("d8").white), (Kind::Rook, true));
        assert_eq!((mate("e8").kind, mate("e8").white), (Kind::King, false));
        assert_eq!((mate("e6").kind, mate("e6").white), (Kind::Queen, false));
        assert_eq!(pos.men.iter().filter(|m| m.alive).count(), 20);
    }

    /// Plays `moves` (from, to, san) from the start.
    fn replay(moves: &[(&str, &str, &'static str)]) -> (Position, Vec<Played>) {
        let mut pos = Position::start();
        let played = moves.iter().map(|&(f, t, san)| pos.play(&ply(f, t, san))).collect();
        (pos, played)
    }

    #[test]
    fn en_passant_takes_the_pawn_beside() {
        let (pos, played) = replay(&[
            ("e2", "e4", "e4"),
            ("a7", "a6", "a6"),
            ("e4", "e5", "e5"),
            ("d7", "d5", "d5"),
            ("e5", "d6", "exd6"),
        ]);
        let last = played[4];
        assert!(last.en_passant);
        assert_eq!(last.captured, Some(16 + 3), "the d-pawn");
        assert!(!pos.men[16 + 3].alive);
        assert_eq!(pos.at(sq("d6")), Some(8 + 4));
        assert_eq!(pos.at(sq("d5")), None);
        assert!(played[..4].iter().all(|p| !p.en_passant));
    }

    #[test]
    fn promotion_changes_the_pawn() {
        assert_eq!(promotion("e8=Q"), Some(Kind::Queen));
        assert_eq!(promotion("bxa1=N+"), Some(Kind::Knight));
        assert_eq!(promotion("Qe8"), None);
        let (pos, played) = replay(&[
            ("h2", "h4", "h4"),
            ("g7", "g5", "g5"),
            ("h4", "g5", "hxg5"),
            ("h7", "h6", "h6"),
            ("g5", "h6", "gxh6"),
            ("a7", "a6", "a6"),
            ("h6", "h7", "h7"),
            ("a6", "a5", "a5"),
            ("h7", "g8", "hxg8=Q"),
        ]);
        let last = played[8];
        assert_eq!(last.promoted, Some(Kind::Queen));
        assert_eq!(last.captured, Some(24 + 6), "the g8 knight");
        assert!(!last.en_passant);
        let m = pos.men[last.mover];
        assert_eq!((m.kind, m.white, m.square), (Kind::Queen, true, sq("g8")));
    }

    #[test]
    fn labels() {
        assert_eq!(move_label(0), "1. e4");
        assert_eq!(move_label(1), "1… e5");
        assert_eq!(move_label(32), "17. Rd8#");
    }
}
