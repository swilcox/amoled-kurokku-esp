//! `chess`: the Opera Game (Morphy, Paris 1858) replayed on a wooden board
//! seen from behind White. Pieces hop from square to square, captured men
//! pop off, the last move's squares light up, and a checked king's square
//! glows red; each move is captioned in notation and in words. After the
//! mate it holds, then the board resets itself — pieces hop home a few at a
//! time, captured ones pop back up — and the game starts over.
//!
//! The pieces are ray-traced at build time from this camera, one sprite per
//! kind, color and rank (`build_support/chess.rs`). The board is worked out
//! per pixel in fixed point from per-row tables. Only what changed is
//! redrawn: a moving piece and its shadow, marked squares, the caption.

pub mod game;
pub mod view;

use self::game::{file, rank, Kind, Played, Ply, Position, Square, MEN, PLIES};
use self::view::{square_center, View, FRAME, HALF, THICK};
use super::super::{Step, Widget};
use crate::board::{LCD_H, LCD_W};
use crate::clock::LocalTime;
use crate::color::{rgb565, to_wire};
use crate::fonts::{TEXT_S, TEXT_XS};
use crate::gfx::{blend565_8, Canvas, Rect, Scene, SCREEN};
use crate::sprites::chess::{Sprite, KEY, PIECES};

/// Timeline, ms: the starting position, each ply (moving, then a pause to
/// read the caption), the final position, and the reset before a replay.
/// Pieces head home `RESET_STAGGER` apart, each hop taking `RESET_HOP`;
/// only a few are ever in the air, so every frame stays cheap.
const INTRO: u32 = 3500;
const MOVE: u32 = 1100;
const PAUSE: u32 = 1300;
const PLY: u32 = MOVE + PAUSE;
const HOLD: u32 = 7000;
const RESET_STAGGER: u32 = 320;
const RESET_HOP: u32 = 750;
const GAME: u32 = INTRO + PLIES.len() as u32 * PLY;

/// How long the reset takes: until the last man is home.
fn reset_ms() -> u32 {
    plan().len() as u32 * RESET_STAGGER + RESET_HOP
}

/// The whole cycle, ms.
pub fn cycle() -> u32 {
    GAME + HOLD + reset_ms()
}

/// Caption: two centered lines above the board.
const LINE1: i32 = 54;
const LINE2: i32 = 88;
const CAPTION: Rect = Rect::new(0, 0, LCD_W as i32 - 1, 97);

/// Fixed point: board coordinates in 1/65536 square.
const ONE: i32 = 1 << 16;
const EDGE: i32 = ((HALF + FRAME) * ONE as f32) as i32;
const PLAY: i32 = (HALF * ONE as f32) as i32;

/// Board materials, each a ramp of brightness levels.
const LEVELS: usize = 64;
/// The level that shows a material at its own color.
const UNIT: i32 = 48;
const LIGHT: usize = 0;
const DARK: usize = 1;
const LIGHT_MARK: usize = 2;
const DARK_MARK: usize = 3;
const LIGHT_CHECK: usize = 4;
const DARK_CHECK: usize = 5;
const WOOD: usize = 6;
const SIDE: usize = 7;

const DITHER: [[i32; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];

/// Where a man is drawn: board position, height above it, opacity.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Drawn {
    kind: Kind,
    white: bool,
    x: f32,
    z: f32,
    lift: f32,
    alpha: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Caption {
    Title,
    Ply(usize),
    Mate,
}

/// Everything on screen at one moment.
#[derive(Clone, Debug, PartialEq)]
struct Frame {
    men: [Option<Drawn>; MEN],
    /// The last move's squares.
    marked: Option<(Square, Square)>,
    /// A checked king's square and how strongly it glows.
    check: Option<(Square, u8)>,
    caption: Caption,
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn at_rest(pos: &Position, alpha: u8) -> [Option<Drawn>; MEN] {
    core::array::from_fn(|i| {
        let m = pos.men[i];
        m.alive.then(|| {
            let (x, z) = square_center(file(m.square), rank(m.square));
            Drawn { kind: m.kind, white: m.white, x, z, lift: 0.0, alpha }
        })
    })
}

/// Slide a man between squares, hopping `hop` squares high at the middle.
fn travel(d: &mut Drawn, from: Square, to: Square, t: f32, hop: f32) {
    let (x0, z0) = square_center(file(from), rank(from));
    let (x1, z1) = square_center(file(to), rank(to));
    let s = smooth(t);
    d.x = x0 + (x1 - x0) * s;
    d.z = z0 + (z1 - z0) * s;
    d.lift = hop * 4.0 * s * (1.0 - s);
}

fn hop_height(kind: Kind, from: Square, to: Square) -> f32 {
    let (df, dr) = (file(from).abs_diff(file(to)) as f32, rank(from).abs_diff(rank(to)) as f32);
    match kind {
        Kind::Knight => 0.9,
        _ => 0.2 + 0.07 * (df * df + dr * dr).sqrt(),
    }
}

/// The king of the side that is to move after `n` plies.
fn king_square(pos: &Position, white: bool) -> Square {
    pos.men.iter().find(|m| m.alive && m.kind == Kind::King && m.white == white).map_or(0, |m| m.square)
}

/// The order men go home after the game: each man not already on its
/// starting square, with where it stands (None if it was captured) and its
/// home. A man goes once its home is free; any cycle is broken by order.
fn reset_plan(end: &Position) -> Vec<(usize, Option<Square>, Square)> {
    let home = Position::start();
    let mut occupied = [false; 64];
    for m in end.men.iter().filter(|m| m.alive) {
        occupied[m.square as usize] = true;
    }
    let mut todo: Vec<usize> = (0..MEN).filter(|&i| end.men[i] != home.men[i]).collect();
    let mut plan = Vec::with_capacity(todo.len());
    while !todo.is_empty() {
        let pick = todo.iter().position(|&i| !occupied[home.men[i].square as usize]).unwrap_or(0);
        let i = todo.remove(pick);
        let from = end.men[i].alive.then_some(end.men[i].square);
        if let Some(f) = from {
            occupied[f as usize] = false;
        }
        occupied[home.men[i].square as usize] = true;
        plan.push((i, from, home.men[i].square));
    }
    plan
}

/// The game's final position.
fn end() -> &'static Position {
    static END: std::sync::OnceLock<Position> = std::sync::OnceLock::new();
    END.get_or_init(|| Position::after(PLIES.len()))
}

/// `reset_plan` for this game, worked out once.
fn plan() -> &'static [(usize, Option<Square>, Square)] {
    static PLAN: std::sync::OnceLock<Vec<(usize, Option<Square>, Square)>> = std::sync::OnceLock::new();
    PLAN.get_or_init(|| reset_plan(end()))
}

/// A man vanishing where it stands (`k` 0→1), the way captured men go.
fn pop_out(d: &mut Drawn, k: f32) {
    let k = smooth(k);
    d.alpha = (255.0 * (1.0 - k)) as u8;
    d.lift = 0.45 * k;
}

/// A man appearing where it stands (`k` 0→1), the reverse of `pop_out`.
fn pop_in(d: &mut Drawn, k: f32) {
    let k = smooth(k);
    d.alpha = (255.0 * k) as u8;
    d.lift = 0.45 * (1.0 - k);
}

/// The board putting itself back from `end`, `t` ms into the reset.
fn resetting(end: &Position, plan: &[(usize, Option<Square>, Square)], t: u32) -> [Option<Drawn>; MEN] {
    let home = at_rest(&Position::start(), 255);
    let mut men = at_rest(end, 255);
    for (k, &(i, from, to)) in plan.iter().enumerate() {
        let start = k as u32 * RESET_STAGGER;
        if t < start {
            continue;
        }
        let p = (t - start) as f32 / RESET_HOP as f32;
        let mut d = home[i].unwrap();
        if p < 1.0 {
            match from {
                // A promoted man turns back into a pawn: it vanishes where
                // it stands and the pawn pops up at home.
                Some(_) if end.men[i].kind != d.kind => {
                    if p < 0.5 {
                        d = men[i].unwrap();
                        pop_out(&mut d, p * 2.0);
                    } else {
                        pop_in(&mut d, p * 2.0 - 1.0);
                    }
                }
                Some(from) => {
                    let hop = hop_height(d.kind, from, to);
                    travel(&mut d, from, to, p, hop);
                }
                // Captured men pop back up, the reverse of being taken.
                None => pop_in(&mut d, p),
            }
        }
        men[i] = (d.alpha > 0).then_some(d);
    }
    men
}

/// The men `p` (0→1) of the way through playing `ply` from `before`.
fn moving(before: &Position, ply: &Ply, p: f32) -> [Option<Drawn>; MEN] {
    let mut after = before.clone();
    let Played { mover, captured, rook, promoted, .. } = after.play(ply);
    let mut men = at_rest(&after, 255);
    let was = at_rest(before, 255);
    // A promoting pawn lands by 0.7, then turns into its new piece.
    let land = if promoted.is_some() { 0.7 } else { 1.0 };
    let mut d = was[mover].unwrap();
    if let Some((rook_from, rook_to)) = ply.rook {
        // Castling: the king steps across, then the rook hops over it.
        travel(&mut d, ply.from, ply.to, p / 0.6, 0.25);
        let mut r = was[rook.unwrap()].unwrap();
        travel(&mut r, rook_from, rook_to, (p - 0.4) / 0.6, 0.9);
        men[rook.unwrap()] = Some(r);
    } else {
        let hop = hop_height(d.kind, ply.from, ply.to);
        travel(&mut d, ply.from, ply.to, p / land, hop);
    }
    if promoted.is_some() && p >= land {
        let q = (p - land) / (1.0 - land);
        if q >= 0.5 {
            d = men[mover].unwrap();
            pop_in(&mut d, q * 2.0 - 1.0);
        } else {
            pop_out(&mut d, q * 2.0);
        }
    }
    men[mover] = (d.alpha > 0).then_some(d);
    // The captured man (beside the pawn, en passant) pops up and vanishes
    // as the attacker lands.
    if let Some(c) = captured {
        let mut v = was[c].unwrap();
        pop_out(&mut v, (p / land - 0.72) / 0.28);
        men[c] = (v.alpha > 0).then_some(v);
    }
    men
}

/// What's on screen `t` ms into a cycle.
fn frame_at(t: u32) -> Frame {
    let t = t % cycle();
    if t < INTRO {
        return Frame { men: at_rest(&Position::start(), 255), marked: None, check: None, caption: Caption::Title };
    }
    if t >= GAME + HOLD {
        return Frame { men: resetting(end(), plan(), t - GAME - HOLD), marked: None, check: None, caption: Caption::Mate };
    }
    if t >= GAME {
        let pos = end();
        let since = t - GAME;
        let last = PLIES[PLIES.len() - 1];
        // The mated king's square pulses.
        let phase = since as f32 / 1400.0 * core::f32::consts::TAU;
        let glow = (150.0 + 90.0 * phase.sin()) as u8;
        return Frame {
            men: at_rest(pos, 255),
            marked: Some((last.from, last.to)),
            check: Some((king_square(pos, false), glow & !7)),
            caption: Caption::Mate,
        };
    }
    let n = ((t - INTRO) / PLY) as usize;
    let into = (t - INTRO) % PLY;
    let ply = &PLIES[n];
    let before = Position::after(n);
    let marked = Some((ply.from, ply.to));
    if into < MOVE {
        let men = moving(&before, ply, into as f32 / MOVE as f32);
        return Frame { men, marked, check: None, caption: Caption::Ply(n) };
    }
    let mut pos = before;
    pos.play(ply);
    let mut frame = Frame { men: at_rest(&pos, 255), marked, check: None, caption: Caption::Ply(n) };
    if ply.san.ends_with('+') {
        let k = (into - MOVE) as f32 / PAUSE as f32;
        let glow = (230.0 * (k * core::f32::consts::PI).sin()) as u8 & !7;
        frame.check = Some((king_square(&pos, n % 2 == 1), glow));
    }
    frame
}

fn kind_name(k: Kind) -> &'static str {
    match k {
        Kind::Pawn => "Pawn",
        Kind::Knight => "Knight",
        Kind::Bishop => "Bishop",
        Kind::Rook => "Rook",
        Kind::Queen => "Queen",
        Kind::King => "King",
    }
}

/// The caption's two lines.
fn caption_text(c: Caption) -> (String, String) {
    match c {
        Caption::Title => (game::TITLE.into(), game::EVENT.into()),
        Caption::Mate => ("Checkmate!".into(), game::RESULT.into()),
        Caption::Ply(n) => {
            let ply = &PLIES[n];
            let words = match ply.note {
                Some(note) => note.into(),
                None => {
                    let fits = |w: &String| TEXT_XS.text_width(w) <= LCD_W as i32 - 20;
                    let forms = plain_words(&Position::after(n), ply);
                    forms.iter().find(|w| fits(w)).unwrap_or(&forms[forms.len() - 1]).clone()
                }
            };
            (game::move_label(n), words)
        }
    }
}

/// A move in words, longest first, each form shorter than the one
/// before: "Pawn takes knight, promotes to queen, check!", then "Takes
/// knight and queens, check!", then without the check (the notation line
/// still shows it).
fn plain_words(before: &Position, ply: &Ply) -> Vec<String> {
    let played = before.clone().play(ply);
    let mover = kind_name(before.men[played.mover].kind);
    let san = ply.san.trim_end_matches(['+', '#']);
    let square = san.split('=').next().unwrap_or(san);
    let to = &square[square.len() - 2..];
    let ep = if played.en_passant { " en passant" } else { "" };
    let victim = played.captured.map(|c| kind_name(before.men[c].kind).to_lowercase());
    let (long, short) = match (san, &victim, played.promoted) {
        ("O-O-O", ..) => ("Castles queenside".into(), None),
        ("O-O", ..) => ("Castles kingside".into(), None),
        (_, Some(v), None) => (format!("{mover} takes {v}{ep}"), (mover == "Pawn").then(|| format!("Takes {v}{ep}"))),
        (_, None, None) => (format!("{mover} to {to}"), None),
        (_, v, Some(k)) => {
            let k = kind_name(k).to_lowercase();
            let becomes = if k == "queen" { "queens".to_string() } else { format!("becomes a {k}") };
            match v {
                Some(v) => (format!("Pawn takes {v}, promotes to {k}"), Some(format!("Takes {v} and {becomes}"))),
                None => (format!("Pawn promotes to {k}"), Some(format!("Pawn {becomes}"))),
            }
        }
    };
    let check = if ply.san.ends_with('#') {
        ", checkmate!"
    } else if ply.san.ends_with('+') {
        ", check!"
    } else {
        ""
    };
    let short = short.unwrap_or_else(|| long.clone());
    let mut forms = vec![format!("{long}{check}"), format!("{short}{check}"), short];
    forms.dedup();
    forms
}

/// Per-row tables for the board: where each screen row meets the board's
/// top and its front edge, and how far one pixel reaches there.
#[derive(Clone, Copy, Default)]
struct Row {
    /// Top: depth of the row (board units), x per pixel, pixels (1/256)
    /// per board unit across x and z (16.16), coverage.
    wz: i32,
    kx: i32,
    rkx: i32,
    rdz: i32,
    top: u8,
    /// Front face: height of the row, x per pixel, pixels per board unit
    /// across x, coverage.
    wy: i32,
    fkx: i32,
    rfkx: i32,
    face: u8,
    /// Columns that can show any board.
    x0: i32,
    x1: i32,
}

/// Pixels (in 1/256) per board unit, 16.16, given board units per pixel:
/// worked out once per row so pixels need no division.
fn recip(per_px: f32) -> i32 {
    (256.0 * 65536.0 / (per_px * ONE as f32).max(1.0)) as i32
}

/// Distance in 1/256 pixel across `dist` board units.
fn to_px(dist: i32, recip: i32) -> i32 {
    ((dist as i64 * recip as i64) >> 16).clamp(-65536, 65536) as i32
}

/// 0-255 coverage of a pixel whose center is `dist` (board units) inside an
/// edge.
fn coverage(dist: i32, recip: i32) -> u8 {
    (128 + to_px(dist, recip)).clamp(0, 255) as u8
}

/// Where a man's sprite and shadow go this frame.
#[derive(Clone, Copy)]
struct Placed {
    sprite: &'static Sprite,
    /// Anchor (base center) on screen, 1/256 px.
    sx8: i32,
    sy8: i32,
    /// Source pixels per screen pixel, 16.16; `exact` = 1:1, whole pixels.
    inv16: i32,
    exact: bool,
    alpha: u8,
    rect: Rect,
    /// Shadow center (board units, 1/1024 square), 2^32 / radius², and
    /// darkness.
    shadow: (i32, i32, i32, u8),
    shadow_rect: Rect,
    z: f32,
}

impl Placed {
    fn footprint(&self) -> Rect {
        self.rect.union(&self.shadow_rect)
    }
}

/// Base radius of each kind, for its shadow (board units).
fn foot_radius(k: Kind) -> f32 {
    match k {
        Kind::Pawn => 0.27,
        Kind::Knight | Kind::Rook => 0.31,
        Kind::Bishop => 0.3,
        Kind::Queen => 0.34,
        Kind::King => 0.35,
    }
}

fn screen_box(view: &View, pts: impl IntoIterator<Item = [f32; 3]>) -> Rect {
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for p in pts {
        let (sx, sy, _) = view.project(p);
        (x0, y0, x1, y1) = (x0.min(sx), y0.min(sy), x1.max(sx), y1.max(sy));
    }
    Rect::new(x0.floor() as i32 - 1, y0.floor() as i32 - 1, x1.ceil() as i32 + 1, y1.ceil() as i32 + 1)
}

fn place(view: &View, d: &Drawn) -> Placed {
    let r = (d.z + 3.5).round().clamp(0.0, 7.0);
    let sprite = &PIECES[d.kind.index()][!d.white as usize][r as usize];
    let (sx, sy, zc) = view.project([d.x, d.lift, d.z]);
    let scale = view.depth(0.0, r - 3.5) / zc;
    let exact = d.lift == 0.0 && d.alpha == 255 && r == d.z + 3.5;
    let (sx8, sy8) = ((sx * 256.0).round() as i32, (sy * 256.0).round() as i32);
    let rect = if exact {
        let tx = (sx8 - sprite.ax16 * 16 + 128) >> 8;
        let ty = (sy8 - sprite.ay16 * 16 + 128) >> 8;
        Rect::from_size(tx, ty, sprite.w as i32, sprite.h as i32)
    } else {
        let (ax, ay) = (sprite.ax16 as f32 / 16.0, sprite.ay16 as f32 / 16.0);
        Rect::new(
            (sx - ax * scale).floor() as i32 - 1,
            (sy - ay * scale).floor() as i32 - 1,
            (sx + (sprite.w as f32 - ax) * scale).ceil() as i32 + 1,
            (sy + (sprite.h as f32 - ay) * scale).ceil() as i32 + 1,
        )
    };
    // The shadow falls away from the light, softer and wider when lifted.
    let away = (-KEY[0] / KEY[1], -KEY[2] / KEY[1]);
    let reach = 0.12 + d.lift;
    let (cx, cz) = (d.x + away.0 * reach, d.z + away.1 * reach);
    let radius = foot_radius(d.kind) * (1.1 + 0.5 * d.lift);
    let dark = (150.0 * (1.0 - 0.55 * d.lift.min(1.0)) * d.alpha as f32 / 255.0) as u8;
    let shadow_rect = screen_box(view, [-1.0f32, 1.0].into_iter().flat_map(|a| [-1.0f32, 1.0].map(|b| [cx + a * radius, 0.0, cz + b * radius])));
    Placed {
        sprite,
        sx8,
        sy8,
        inv16: (65536.0 / scale) as i32,
        exact,
        alpha: d.alpha,
        rect,
        shadow: ((cx * 1024.0) as i32, (cz * 1024.0) as i32, (4294967296.0 / (radius * 1024.0).powi(2)) as i32, dark),
        shadow_rect,
        z: d.z,
    }
}

pub struct Chess {
    view: View,
    rows: Vec<Row>,
    /// Material ramps, RGB565.
    ramps: [[u16; LEVELS]; 8],
    /// Wood grain: brightness offsets in 1/16 level.
    grain: [i8; 256],
    frame: Frame,
    /// This frame's men, far to near.
    placed: Vec<Placed>,
    lines: (String, String),
    drawn: Option<(Frame, Vec<(usize, Placed)>)>,
    start_ms: Option<u32>,
}

impl Default for Chess {
    fn default() -> Self {
        Self::new()
    }
}

fn ramp(rgb: [f32; 3]) -> [u16; LEVELS] {
    core::array::from_fn(|i| {
        let k = i as f32 / UNIT as f32;
        let c = rgb.map(|v| (v * k).clamp(0.0, 255.0) as u8);
        rgb565(c[0], c[1], c[2])
    })
}

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t)
}

impl Chess {
    pub fn new() -> Self {
        let view = View::new();
        let e = HALF + FRAME;
        let mut rows = vec![Row::default(); LCD_H as usize];
        for (y, row) in rows.iter_mut().enumerate() {
            let sy = y as f32 + 0.5;
            let cx = view::CX;
            if let (Some((x0, z)), Some((x1, _)), Some((_, z1))) =
                (view.on_plane(cx, sy, 0.0), view.on_plane(cx + 1.0, sy, 0.0), view.on_plane(cx, sy + 1.0, 0.0))
            {
                let (kx, dz) = (x1 - x0, (z - z1).abs());
                row.wz = (z * ONE as f32) as i32;
                row.kx = (kx * ONE as f32) as i32;
                (row.rkx, row.rdz) = (recip(kx), recip(dz));
                row.top = coverage(EDGE - row.wz, row.rdz).min(coverage(row.wz + EDGE, row.rdz));
            }
            if let (Some((_, wy)), Some((x1, _)), Some((_, wy1))) =
                (view.on_wall(cx, sy, -e), view.on_wall(cx + 1.0, sy, -e), view.on_wall(cx, sy + 1.0, -e))
            {
                let (x0, _) = view.on_wall(cx, sy, -e).unwrap();
                row.wy = (wy * ONE as f32) as i32;
                row.fkx = ((x1 - x0) * ONE as f32) as i32;
                row.rfkx = recip(x1 - x0);
                let rdy = recip((wy - wy1).abs());
                let thick = (THICK * ONE as f32) as i32;
                row.face = coverage(-row.wy, rdy).min(coverage(row.wy + thick, rdy));
            }
            let k = if row.top > 0 { row.kx } else { row.fkx };
            if row.top > 0 || row.face > 0 {
                let half = (EDGE / k.max(1)) + 2;
                row.x0 = (LCD_W as i32 / 2 - half).max(0);
                row.x1 = (LCD_W as i32 / 2 + half).min(LCD_W as i32 - 1);
            }
        }
        let light = [224.0, 192.0, 142.0];
        let dark = [124.0, 80.0, 47.0];
        let mark = [250.0, 222.0, 96.0];
        let red = [235.0, 45.0, 35.0];
        let ramps = [
            ramp(light),
            ramp(dark),
            ramp(mix(light, mark, 0.5)),
            ramp(mix(dark, mark, 0.45)),
            ramp(mix(light, red, 0.75)),
            ramp(mix(dark, red, 0.75)),
            ramp([84.0, 47.0, 26.0]),
            ramp([60.0, 33.0, 18.0]),
        ];
        // A few sines at odd frequencies make streaky grain.
        let grain = core::array::from_fn(|i| {
            let a = i as f32 / 256.0 * core::f32::consts::TAU;
            let g = 0.55 * (3.0 * a + 0.7).sin() + 0.3 * (11.0 * a + 2.1).sin() + 0.25 * (29.0 * a + 4.0).sin();
            (g * 22.0) as i8
        });
        Self {
            view,
            rows,
            ramps,
            grain,
            frame: frame_at(0),
            placed: Vec::new(),
            lines: (String::new(), String::new()),
            drawn: None,
            start_ms: None,
        }
    }

    /// Brightness (1/16 level) of the light pool at board point (x, z).
    fn light(x: i32, z: i32) -> i32 {
        let (dx, dz) = ((x + ONE) >> 8, (z + 3 * ONE / 2) >> 8);
        52 * 16 - ((dx * dx + dz * dz) * 5 >> 16)
    }

    fn shade(&self, material: usize, level16: i32) -> u16 {
        self.ramps[material][(level16 >> 4).clamp(0, LEVELS as i32 - 1) as usize]
    }

    /// Color of square (f, r) at board point (x, z), or of the frame if
    /// it's off the board.
    fn square(&self, f: i32, r: i32, x: i32, z: i32, level16: i32) -> u16 {
        if !(0..8).contains(&f) || !(0..8).contains(&r) {
            return self.frame_wood(x, z, level16);
        }
        let s = (r * 8 + f) as Square;
        let light = (f + r) & 1 == 1;
        let marked = self.frame.marked.is_some_and(|(a, b)| a == s || b == s);
        let material = match (light, marked) {
            (true, false) => LIGHT,
            (false, false) => DARK,
            (true, true) => LIGHT_MARK,
            (false, true) => DARK_MARK,
        };
        // Grain runs across alternate squares; each square its own plank.
        let hash = (s as i32).wrapping_mul(0x9E37) >> 3 & 255;
        let along = if light { x } else { z };
        let tint = (hash & 15) - 8;
        let level16 = level16 + self.grain[((along >> 9) + hash) as usize & 255] as i32 + tint * 2;
        let c = self.shade(material, level16);
        match self.frame.check {
            Some((k, glow)) if k == s && glow > 0 => {
                let red = self.shade(if light { LIGHT_CHECK } else { DARK_CHECK }, level16);
                blend565_8(c, red, glow)
            }
            _ => c,
        }
    }

    fn frame_wood(&self, x: i32, z: i32, level16: i32) -> u16 {
        // Grain along each side's length.
        let along = if x.abs() > z.abs() { x } else { z };
        self.shade(WOOD, level16 + self.grain[(along >> 8) as usize & 255] as i32)
    }

    /// Board top at (x, z), antialiased between squares.
    fn top(&self, x: i32, z: i32, row: &Row, dither: i32) -> u16 {
        let level16 = Self::light(x, z) + dither;
        if x.abs() >= PLAY || z.abs() >= PLAY {
            return self.frame_wood(x, z, level16);
        }
        let (fx, fz) = (x + PLAY, z + PLAY);
        let (f, r) = (fx >> 16, fz >> 16);
        let c = self.square(f, r, x, z, level16);
        // Within half a pixel of a square's edge, mix in the neighbor.
        let (ex, ez) = (fx & 0xFFFF, fz & 0xFFFF);
        let (nx, nz) = (ex.min(ONE - ex), ez.min(ONE - ez));
        let (px, pz) = (to_px(nx, row.rkx), to_px(nz, row.rdz));
        let near = px.min(pz);
        if near >= 128 {
            return c;
        }
        let (gf, gr) = if px <= pz { (if ex < ONE / 2 { f - 1 } else { f + 1 }, r) } else { (f, if ez < ONE / 2 { r - 1 } else { r + 1 }) };
        let n = self.square(gf, gr, x, z, level16);
        blend565_8(n, c, (128 + near) as u8)
    }

    fn paint_board(&self, c: &mut Canvas) {
        let area = c.area();
        c.rows(area, |y, x0, out| {
            let row = &self.rows[y as usize];
            out.fill(0);
            if row.top == 0 && row.face == 0 {
                return;
            }
            let lo = row.x0.max(x0);
            let hi = row.x1.min(x0 + out.len() as i32 - 1);
            for x in lo..=hi {
                let dither = DITHER[(y & 3) as usize][(x & 3) as usize];
                let mut px = 0u16;
                if row.face > 0 {
                    let wx = (x - LCD_W as i32 / 2) * row.fkx + row.fkx / 2;
                    let cov = coverage(EDGE - wx.abs(), row.rfkx).min(row.face);
                    if cov > 0 {
                        let level16 = 40 * 16 + (row.wy * 40 >> 12) + dither + self.grain[(wx >> 8) as usize & 255] as i32;
                        px = blend565_8(px, self.shade(SIDE, level16), cov);
                    }
                }
                if row.top > 0 {
                    let wx = (x - LCD_W as i32 / 2) * row.kx + row.kx / 2;
                    let cov = coverage(EDGE - wx.abs(), row.rkx).min(row.top);
                    if cov > 0 {
                        px = blend565_8(px, self.top(wx, row.wz, row, dither), cov);
                    }
                }
                out[(x - x0) as usize] = to_wire(px);
            }
        });
    }

    fn paint_shadow(&self, c: &mut Canvas, p: &Placed) {
        let (cx, cz, inv_r2, dark) = p.shadow;
        if dark == 0 {
            return;
        }
        c.rows(p.shadow_rect, |y, x0, out| {
            let row = &self.rows[y as usize];
            if row.top == 0 {
                return;
            }
            let dz = (row.wz >> 6) - cz;
            for (i, px) in out.iter_mut().enumerate() {
                let wx = (x0 + i as i32 - LCD_W as i32 / 2) * row.kx + row.kx / 2;
                let dx = (wx >> 6) - cx;
                // (distance / radius)², 0-256 inside.
                let q = (((dx * dx + dz * dz) as i64 * inv_r2 as i64) >> 24).min(256) as i32;
                if q < 256 {
                    let k = 256 - q;
                    let a = (dark as i32 * k * k >> 16) as u8;
                    *px = to_wire(blend565_8(to_wire(*px), 0, a));
                }
            }
        });
    }

    fn paint_piece(&self, c: &mut Canvas, p: &Placed) {
        let s = p.sprite;
        let (w, h) = (s.w as i32, s.h as i32);
        let data = s.data.bytes();
        if data.len() < (w * h * 3) as usize {
            return;
        }
        let (rgb, alpha) = data.split_at((w * h * 2) as usize);
        let color = |i: usize| u16::from_le_bytes([rgb[2 * i], rgb[2 * i + 1]]);
        if p.exact {
            let (tx, ty) = (p.rect.x0, p.rect.y0);
            c.rows(p.rect, |y, x0, out| {
                let line = ((y - ty) * w) as usize;
                for (i, px) in out.iter_mut().enumerate() {
                    let at = line + (x0 + i as i32 - tx) as usize;
                    match alpha[at] {
                        0 => {}
                        255 => *px = to_wire(color(at)),
                        a => *px = to_wire(blend565_8(to_wire(*px), color(at), a)),
                    }
                }
            });
            return;
        }
        // Scaled and at a fraction of a pixel: bilinear, weighted by
        // coverage so edges don't pick up the transparent pixels' color.
        let texel = |x: i32, y: i32| -> (u32, u32, u32, u32) {
            if x < 0 || y < 0 || x >= w || y >= h {
                return (0, 0, 0, 0);
            }
            let i = (y * w + x) as usize;
            let c = color(i) as u32;
            (alpha[i] as u32, c >> 11, c >> 5 & 63, c & 31)
        };
        let inv = p.inv16 as i64;
        c.rows(p.rect, |y, x0, out| {
            let v = ((((y << 8) + 128 - p.sy8) as i64 * inv) >> 8) as i32 + s.ay16 * 4096 - 32768;
            let (iv, fv) = (v >> 16, (v >> 10 & 63) as u32);
            let mut u = ((((x0 << 8) + 128 - p.sx8) as i64 * inv) >> 8) as i32 + s.ax16 * 4096 - 32768;
            for px in out.iter_mut() {
                let (iu, fu) = (u >> 16, (u >> 10 & 63) as u32);
                u += p.inv16;
                let (mut sa, mut sr, mut sg, mut sb) = (0u32, 0u32, 0u32, 0u32);
                for (dx, dy, wt) in [(0, 0, (64 - fu) * (64 - fv)), (1, 0, fu * (64 - fv)), (0, 1, (64 - fu) * fv), (1, 1, fu * fv)] {
                    let (a, r, g, b) = texel(iu + dx, iv + dy);
                    let wa = wt * a;
                    sa += wa;
                    sr += wa * r;
                    sg += wa * g;
                    sb += wa * b;
                }
                if sa == 0 {
                    continue;
                }
                let a = ((sa >> 12) * p.alpha as u32 / 255) as u8;
                let c = ((sr / sa) << 11 | (sg / sa) << 5 | (sb / sa)) as u16;
                *px = to_wire(blend565_8(to_wire(*px), c, a));
            }
        });
    }

    fn square_rect(&self, s: Square) -> Rect {
        let (x, z) = square_center(file(s), rank(s));
        screen_box(&self.view, [(-0.5, -0.5), (0.5, -0.5), (-0.5, 0.5), (0.5, 0.5)].map(|(a, b)| [x + a, 0.0, z + b]))
    }

    fn marked_squares(f: &Frame) -> Vec<(Square, u8)> {
        let mut v = Vec::new();
        if let Some((a, b)) = f.marked {
            v.extend([(a, 255), (b, 255)]);
        }
        if let Some((k, glow)) = f.check {
            v.push((k, glow));
        }
        v
    }
}

/// Where the caption's two lines can put ink.
fn caption_rect(lines: &(String, String)) -> Rect {
    let w = TEXT_S.text_width(&lines.0).max(TEXT_XS.text_width(&lines.1)) / 2 + 6;
    let cx = LCD_W as i32 / 2;
    Rect::new(cx - w, CAPTION.y0, cx + w, CAPTION.y1)
}

fn area(r: &Rect) -> i64 {
    r.width() as i64 * r.height() as i64
}

/// Merge overlapping rectangles where their union costs no more than
/// painting both, so overlaps aren't painted twice. Others stay separate:
/// merging, say, the caption with a piece down the board would repaint
/// everything between them.
fn merge(mut v: Vec<Rect>) -> Vec<Rect> {
    let mut i = 0;
    while i < v.len() {
        let mut grown = false;
        let mut j = i + 1;
        while j < v.len() {
            if v[i].intersect(&v[j]).is_some() && area(&v[i].union(&v[j])) <= area(&v[i]) + area(&v[j]) {
                v[i] = v[i].union(&v[j]);
                v.swap_remove(j);
                grown = true;
            } else {
                j += 1;
            }
        }
        if !grown {
            i += 1;
        }
    }
    v
}

impl Widget for Chess {
    fn tick(&mut self, now_ms: u32, _local: &LocalTime) -> Step {
        let t = now_ms.wrapping_sub(*self.start_ms.get_or_insert(now_ms));
        let frame = frame_at(t);
        let mut placed: Vec<(usize, Placed)> =
            frame.men.iter().enumerate().filter_map(|(i, d)| d.as_ref().map(|d| (i, place(&self.view, d)))).collect();
        placed.sort_by(|a, b| b.1.z.total_cmp(&a.1.z));
        let caption_changed = self.drawn.as_ref().is_none_or(|(f, _)| f.caption != frame.caption);
        // Only as wide as the old and new text, not the whole strip.
        let mut caption_dirty = None;
        if caption_changed {
            let old = caption_rect(&self.lines);
            self.lines = caption_text(frame.caption);
            caption_dirty = Some(old.union(&caption_rect(&self.lines)));
        }

        let dirty = match self.drawn.take() {
            None => vec![SCREEN],
            Some((old, old_placed)) => {
                let mut dirty = Vec::new();
                for i in 0..MEN {
                    if old.men[i] != frame.men[i] {
                        dirty.extend(old_placed.iter().filter(|(j, _)| *j == i).map(|(_, p)| p.footprint()));
                        dirty.extend(placed.iter().filter(|(j, _)| *j == i).map(|(_, p)| p.footprint()));
                    }
                }
                let (was, now) = (Self::marked_squares(&old), Self::marked_squares(&frame));
                for (s, g) in was.iter().chain(&now) {
                    if was.contains(&(*s, *g)) != now.contains(&(*s, *g)) {
                        dirty.push(self.square_rect(*s));
                    }
                }
                dirty.extend(caption_dirty);
                merge(dirty)
            }
        };
        self.frame = frame.clone();
        self.placed = placed.iter().map(|(_, p)| *p).collect();
        self.drawn = Some((frame, placed));
        Step::Redraw(dirty)
    }

    fn invalidate(&mut self) {
        self.drawn = None;
    }

    fn frame_ms(&self) -> u32 {
        16
    }
}

impl Scene for Chess {
    fn draw(&self, c: &mut Canvas) {
        let area = c.area();
        self.paint_board(c);
        for p in self.placed.iter().filter(|p| p.shadow_rect.intersect(&area).is_some()) {
            self.paint_shadow(c, p);
        }
        for p in self.placed.iter().filter(|p| p.rect.intersect(&area).is_some()) {
            self.paint_piece(c, p);
        }
        if CAPTION.intersect(&area).is_some() {
            let cx = LCD_W as i32 / 2;
            c.text_centered(&TEXT_S, cx, LINE1, &self.lines.0, rgb565(240, 232, 216));
            c.text_centered(&TEXT_XS, cx, LINE2, &self.lines.1, rgb565(176, 160, 136));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::check_incremental;
    use super::*;

    #[test]
    fn timeline() {
        assert_eq!(frame_at(0).caption, Caption::Title);
        assert_eq!(frame_at(0).men, at_rest(&Position::start(), 255));
        // Halfway through 1. e4 the pawn is in the air between e2 and e4.
        let f = frame_at(INTRO + MOVE / 2);
        let pawn = f.men[12].unwrap();
        assert!(pawn.lift > 0.0 && pawn.z > -2.5 && pawn.z < -0.5, "{pawn:?}");
        assert_eq!(f.caption, Caption::Ply(0));
        // After the mate the board resets itself, then the game starts again.
        assert_eq!(frame_at(GAME + 10).caption, Caption::Mate);
        assert_eq!(frame_at(cycle() - 1).men, at_rest(&Position::start(), 255));
        assert_ne!(frame_at(cycle() - RESET_HOP - 1).men, at_rest(&Position::start(), 255));
        assert_eq!(frame_at(cycle()), frame_at(0));
    }

    #[test]
    fn reset_lands_only_on_free_squares() {
        let plan = plan();
        let end = end();
        assert_eq!(plan.len(), (0..MEN).filter(|&i| end.men[i] != Position::start().men[i]).count());
        assert!(plan.len() <= MEN);
        // Replay the plan: nobody arrives on a square someone still holds.
        let mut at: Vec<Option<Square>> = end.men.iter().map(|m| m.alive.then_some(m.square)).collect();
        for (i, _, to) in plan {
            at[*i] = None;
            assert!(!at.contains(&Some(*to)), "{i} lands on an occupied square");
            at[*i] = Some(*to);
        }
        // Never more than a few men in the air at once.
        let busy = |t: u32| (0..plan.len() as u32).filter(|k| t >= k * RESET_STAGGER && t < k * RESET_STAGGER + RESET_HOP).count();
        assert!((0..reset_ms()).step_by(10).all(|t| busy(t) <= 3));
    }

    fn mv(from: &str, to: &str, san: &'static str) -> Ply {
        Ply { from: game::sq(from), to: game::sq(to), rook: None, san, note: None }
    }

    /// The position after `moves` from the start.
    fn after(moves: &[Ply]) -> Position {
        let mut pos = Position::start();
        moves.iter().for_each(|p| {
            pos.play(p);
        });
        pos
    }

    /// e4 a6 e5 d5: White can take d5 en passant.
    fn before_en_passant() -> Position {
        after(&[mv("e2", "e4", "e4"), mv("a7", "a6", "a6"), mv("e4", "e5", "e5"), mv("d7", "d5", "d5")])
    }

    /// White's h-pawn on h7, ready to take the g8 knight and promote.
    fn before_promotion() -> Position {
        after(&[
            mv("h2", "h4", "h4"),
            mv("g7", "g5", "g5"),
            mv("h4", "g5", "hxg5"),
            mv("h7", "h6", "h6"),
            mv("g5", "h6", "gxh6"),
            mv("a7", "a6", "a6"),
            mv("h6", "h7", "h7"),
            mv("a6", "a5", "a5"),
        ])
    }

    #[test]
    fn en_passant_animates_the_pawn_beside() {
        let before = before_en_passant();
        let ply = mv("e5", "d6", "exd6");
        let (white, black) = (8 + 4, 16 + 3);
        let start = moving(&before, &ply, 0.0);
        assert_eq!(start[black], at_rest(&before, 255)[black], "the d5 pawn waits");
        // Late in the move it is rising and fading where it stood, on d5.
        let late = moving(&before, &ply, 0.9)[black].unwrap();
        let (x, z) = square_center(3, 4);
        assert!(late.alpha < 255 && late.lift > 0.0 && (late.x, late.z) == (x, z), "{late:?}");
        let done = moving(&before, &ply, 1.0);
        assert_eq!(done[black], None);
        assert_eq!(done[white].map(|d| (d.x, d.z)), Some(square_center(3, 5)));
        assert_eq!(plain_words(&before, &ply)[0], "Pawn takes pawn en passant");
    }

    #[test]
    fn promotion_turns_the_pawn_into_its_new_piece() {
        let before = before_promotion();
        let ply = mv("h7", "g8", "hxg8=Q");
        let pawn = 8 + 7;
        let kind = |p: f32| moving(&before, &ply, p)[pawn].map(|d| d.kind);
        assert_eq!(kind(0.3), Some(Kind::Pawn), "still a pawn in flight");
        assert_eq!(kind(0.8), Some(Kind::Pawn), "the pawn vanishes on g8");
        assert_eq!(kind(0.95), Some(Kind::Queen), "the queen appears");
        let landed = moving(&before, &ply, 1.0)[pawn].unwrap();
        assert_eq!((landed.kind, landed.alpha, landed.lift), (Kind::Queen, 255, 0.0));
        assert_eq!(moving(&before, &ply, 0.7)[24 + 6], None, "the knight is gone by the landing");
        assert_eq!(plain_words(&before, &ply), ["Pawn takes knight, promotes to queen", "Takes knight and queens"]);
        let push = after(&[mv("a2", "a4", "a4")]);
        assert_eq!(plain_words(&push, &mv("a4", "a5", "a5")), ["Pawn to a5"]);
        let mut quiet = before_promotion();
        quiet.men[24 + 7].alive = false;
        assert_eq!(
            plain_words(&quiet, &mv("h7", "h8", "h8=N+")),
            ["Pawn promotes to knight, check!", "Pawn becomes a knight, check!", "Pawn becomes a knight"]
        );
        // Every form a caption can fall back to fits on screen.
        let fits = |w: &String| TEXT_XS.text_width(w) <= LCD_W as i32 - 20;
        for (pos, p) in [(&before, ply), (&quiet, mv("h7", "h8", "h8=N+")), (&quiet, mv("h7", "h8", "h8=Q+"))] {
            assert!(fits(plain_words(pos, &p).last().unwrap()), "{p:?}");
        }
        let ep = before_en_passant();
        assert!(fits(plain_words(&ep, &mv("e5", "d6", "exd6+")).last().unwrap()));
    }

    #[test]
    fn a_promoted_man_resets_as_a_pawn() {
        let mut end = before_promotion();
        let played = end.play(&mv("h7", "g8", "hxg8=Q"));
        let plan = reset_plan(&end);
        let k = plan.iter().position(|&(i, ..)| i == played.mover).unwrap() as u32;
        let at = |p: f32| resetting(&end, &plan, k * RESET_STAGGER + (p * RESET_HOP as f32) as u32)[played.mover];
        let early = at(0.25).unwrap();
        assert_eq!(early.kind, Kind::Queen);
        assert_eq!((early.x, early.z), square_center(6, 7), "vanishing on g8");
        let late = at(0.75).unwrap();
        assert_eq!(late.kind, Kind::Pawn);
        assert_eq!((late.x, late.z), square_center(7, 1), "appearing on h2");
        let home = resetting(&end, &plan, plan.len() as u32 * RESET_STAGGER + RESET_HOP);
        assert_eq!(home, at_rest(&Position::start(), 255));
    }

    #[test]
    fn captions() {
        assert_eq!(caption_text(Caption::Ply(0)), ("1. e4".into(), "Pawn to e4".into()));
        assert_eq!(caption_text(Caption::Ply(7)).1, "Bishop takes knight");
        assert_eq!(caption_text(Caption::Ply(20)).1, "Bishop takes pawn, check!");
        assert_eq!(caption_text(Caption::Ply(22)).1, "Castles queenside");
        assert_eq!(caption_text(Caption::Ply(30)).1, "Queen sacrifice! Check!");
        assert_eq!(caption_text(Caption::Ply(32)).1, "Rook to d8, checkmate!");
        for n in 0..PLIES.len() {
            let (a, b) = caption_text(Caption::Ply(n));
            assert!(TEXT_S.text_width(&a) < LCD_W as i32 && TEXT_XS.text_width(&b) < LCD_W as i32 - 20, "{a} / {b}");
        }
    }

    #[test]
    fn sprites_are_in_the_pack() {
        for kind in &PIECES {
            for color in kind {
                for s in color {
                    assert_eq!(s.data.bytes().len(), s.w as usize * s.h as usize * 3);
                }
            }
        }
    }

    #[test]
    fn incremental_redraws_match() {
        let t = LocalTime::default();
        // The opening, a capture (4. dxe5), castling, and the final fade.
        let spans = [
            (0, INTRO + PLY),
            (INTRO + 6 * PLY, INTRO + 7 * PLY),
            (INTRO + 22 * PLY, INTRO + 23 * PLY),
            (GAME + HOLD - 200, cycle() + 200),
        ];
        let steps = spans.into_iter().flat_map(|(a, b)| (a..b).step_by(60)).map(|ms| (ms, t));
        check_incremental(Box::new(Chess::new()), steps);
    }
}
