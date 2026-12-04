//! Build-time chess pieces for the `chess` animation.
//!
//! Each piece is modeled as a signed distance field — a lathed Staunton
//! profile, plus crenellations, a mitre slit, a coronet, a cross or a
//! horse's head — and ray-traced from the animation's own camera
//! (`src/widget/anim/chess/view.rs`) standing on the center of each rank,
//! so the view angle matches wherever it's drawn. That gives 6 kinds × 2
//! colors × 8 ranks sprites, each RGB565 plus 8-bit coverage.
//!
//! Rendering takes a few seconds, so the result is cached in OUT_DIR keyed
//! by a hash of this file and the camera's.
//!
//! Emits `$OUT_DIR/chess.rs` (included by `src/sprites.rs`). Each sprite's
//! blob is w*h little-endian u16 RGB565 (straight, not premultiplied) then
//! w*h alpha bytes, both row-major.

use std::fmt::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::assetpack::Pack;
use super::chess_view::{square_center, View, EYE};

type V3 = [f32; 3];
type V2 = [f32; 2];

fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn mul(a: V3, s: f32) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn norm(a: V3) -> V3 {
    mul(a, 1.0 / dot(a, a).sqrt())
}
fn mix3(a: V3, b: V3, t: f32) -> V3 {
    add(a, mul(sub(b, a), t))
}
fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Exact signed distance to a closed polygon (Inigo Quilez's sdPolygon).
fn sd_polygon(v: &[V2], p: V2) -> f32 {
    let d2 = |a: V2| a[0] * a[0] + a[1] * a[1];
    let mut d = d2([p[0] - v[0][0], p[1] - v[0][1]]);
    let mut s = 1.0;
    let mut j = v.len() - 1;
    for i in 0..v.len() {
        let e = [v[j][0] - v[i][0], v[j][1] - v[i][1]];
        let w = [p[0] - v[i][0], p[1] - v[i][1]];
        let k = ((w[0] * e[0] + w[1] * e[1]) / d2(e)).clamp(0.0, 1.0);
        d = d.min(d2([w[0] - e[0] * k, w[1] - e[1] * k]));
        let c = [p[1] >= v[i][1], p[1] < v[j][1], e[0] * w[1] > e[1] * w[0]];
        if c.iter().all(|&b| b) || c.iter().all(|&b| !b) {
            s = -s;
        }
        j = i;
    }
    s * d.sqrt()
}

/// Rounded box centered on the origin.
fn sd_box(p: V3, half: V3, round: f32) -> f32 {
    let q = [0, 1, 2].map(|k| p[k].abs() - half[k] + round);
    let out = [q[0].max(0.0), q[1].max(0.0), q[2].max(0.0)];
    dot(out, out).sqrt() + q[0].max(q[1]).max(q[2]).min(0.0) - round
}

/// A lathe profile in (radius, height), traced up from the foot and closed
/// down the axis.
struct Profile(Vec<V2>);

impl Profile {
    fn new() -> Self {
        Self(vec![[0.0, 0.0]])
    }

    /// Append a point, skipping repeats (a zero-length edge has no
    /// direction).
    fn push(&mut self, p: V2) {
        let last = self.0.last().unwrap();
        if (last[0] - p[0]).abs() > 1e-5 || (last[1] - p[1]).abs() > 1e-5 {
            self.0.push(p);
        }
    }

    fn pt(&mut self, r: f32, y: f32) -> &mut Self {
        self.push([r, y]);
        self
    }

    /// Circular arc around (cx, cy) from angle a0 to a1 (degrees).
    fn arc(&mut self, cx: f32, cy: f32, rad: f32, a0: f32, a1: f32) -> &mut Self {
        let steps = ((a1 - a0).abs() / 8.0).ceil().max(2.0) as usize;
        for k in 0..=steps {
            let a = (a0 + (a1 - a0) * k as f32 / steps as f32).to_radians();
            self.push([cx + rad * a.cos(), cy + rad * a.sin()]);
        }
        self
    }

    /// A smooth (Catmull-Rom) curve from the last point through `pts`.
    fn curve(&mut self, pts: &[V2]) -> &mut Self {
        let n = self.0.len();
        let mut c = vec![self.0[n.saturating_sub(2)], self.0[n - 1]];
        c.extend_from_slice(pts);
        c.push(*pts.last().unwrap());
        for i in 1..c.len() - 2 {
            let (p0, p1, p2, p3) = (c[i - 1], c[i], c[i + 1], c[i + 2]);
            for k in 1..=8 {
                let t = k as f32 / 8.0;
                let (t2, t3) = (t * t, t * t * t);
                let p = [0, 1].map(|j| {
                    0.5 * (2.0 * p1[j]
                        + (p2[j] - p0[j]) * t
                        + (2.0 * p0[j] - 5.0 * p1[j] + 4.0 * p2[j] - p3[j]) * t2
                        + (3.0 * p1[j] - p0[j] - 3.0 * p2[j] + p3[j]) * t3)
                });
                self.push(p);
            }
        }
        self
    }

    /// The common Staunton foot: a rounded plinth, a cove and a bead.
    /// Ends at (0.62 r, 0.16).
    fn foot(&mut self, r: f32) -> &mut Self {
        self.pt(r, 0.0).pt(r, 0.035);
        self.arc(r - 0.03, 0.035, 0.03, 0.0, 90.0);
        self.pt(r * 0.8, 0.075);
        self.arc(r * 0.8, 0.095, 0.02, -90.0, -270.0);
        self.arc(r * 0.8, 0.13, 0.015, -90.0, 90.0);
        self.pt(r * 0.62, 0.16)
    }

    /// A round collar of half-height `h` sticking out to `r` at height y.
    fn collar(&mut self, r: f32, y: f32, h: f32) -> &mut Self {
        self.pt(r - h, y - h);
        self.arc(r - h, y, h, -90.0, 90.0)
    }

    fn close(&mut self) -> Vec<V2> {
        let top = self.0.last().unwrap()[1];
        self.push([0.0, top]);
        std::mem::take(&mut self.0)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Pawn,
    Knight,
    Bishop,
    Rook,
    Queen,
    King,
}

const KINDS: [Kind; 6] = [Kind::Pawn, Kind::Knight, Kind::Bishop, Kind::Rook, Kind::Queen, Kind::King];

struct Model {
    kind: Kind,
    profile: Vec<V2>,
    /// Bounding cylinder.
    radius: f32,
    height: f32,
    /// Knight's head: the silhouette and which way the nose points (x, z).
    head: Vec<V2>,
    facing: V2,
}

fn model(kind: Kind, white: bool) -> Model {
    let mut p = Profile::new();
    let mut head = Vec::new();
    let (radius, height) = match kind {
        Kind::Pawn => {
            p.foot(0.27).curve(&[[0.12, 0.29], [0.085, 0.42]]).collar(0.155, 0.455, 0.018).pt(0.075, 0.49);
            p.arc(0.0, 0.6, 0.13, -55.0, 90.0);
            (0.28, 0.74)
        }
        Kind::Rook => {
            p.foot(0.31).curve(&[[0.175, 0.40], [0.165, 0.60]]).collar(0.225, 0.655, 0.022);
            p.pt(0.2, 0.69).curve(&[[0.215, 0.76], [0.225, 0.9]]).pt(0.225, 0.91).pt(0.15, 0.91).pt(0.15, 0.84);
            (0.32, 0.93)
        }
        Kind::Bishop => {
            p.foot(0.3).curve(&[[0.12, 0.38], [0.085, 0.6]]).collar(0.17, 0.655, 0.02).pt(0.1, 0.69);
            p.collar(0.115, 0.705, 0.012).pt(0.09, 0.725);
            p.curve(&[[0.13, 0.8], [0.14, 0.88], [0.11, 0.98], [0.05, 1.05], [0.035, 1.075]]);
            p.arc(0.0, 1.115, 0.048, -55.0, 90.0);
            (0.31, 1.18)
        }
        Kind::Queen => {
            p.foot(0.34).curve(&[[0.14, 0.45], [0.1, 0.76]]).collar(0.19, 0.82, 0.022).pt(0.12, 0.855);
            p.collar(0.15, 0.875, 0.014).pt(0.105, 0.9);
            p.curve(&[[0.13, 1.04], [0.185, 1.17]]).pt(0.19, 1.19).pt(0.15, 1.2);
            p.curve(&[[0.1, 1.25], [0.045, 1.285]]);
            p.arc(0.0, 1.33, 0.055, -55.0, 90.0);
            (0.35, 1.4)
        }
        Kind::King => {
            p.foot(0.35).curve(&[[0.145, 0.48], [0.105, 0.86]]).collar(0.2, 0.905, 0.022).pt(0.12, 0.94);
            p.collar(0.15, 0.96, 0.014).pt(0.11, 0.985);
            p.curve(&[[0.15, 1.12], [0.175, 1.235]]).pt(0.12, 1.255).curve(&[[0.06, 1.295], [0.04, 1.315]]);
            p.pt(0.0, 1.32);
            (0.36, 1.56)
        }
        Kind::Knight => {
            p.foot(0.31).curve(&[[0.18, 0.22]]).collar(0.21, 0.25, 0.018);
            // Nose towards +u, ears up.
            head = vec![
                [0.17, 0.26],
                [0.19, 0.4],
                [0.165, 0.53],
                [0.13, 0.61],
                [0.235, 0.655],
                [0.305, 0.715],
                [0.315, 0.785],
                [0.275, 0.855],
                [0.14, 0.965],
                [0.085, 1.04],
                [0.07, 1.125],
                [0.01, 1.045],
                [-0.06, 1.0],
                [-0.15, 0.885],
                [-0.2, 0.7],
                [-0.215, 0.5],
                [-0.2, 0.26],
            ];
            (0.33, 1.14)
        }
    };
    // Knights look left, turned a little towards the viewer.
    let _ = white;
    let facing = [-0.85, -0.53];
    Model { kind, profile: p.close(), radius, height, head, facing }
}

impl Model {
    fn sdf(&self, p: V3) -> f32 {
        let r = (p[0] * p[0] + p[2] * p[2]).sqrt();
        // Cheap bound first: the distance to the bounding cylinder never
        // exceeds the distance to the piece.
        let bound = (r - self.radius).max(-p[1]).max(p[1] - self.height);
        if bound > 0.05 {
            return bound;
        }
        let mut d = sd_polygon(&self.profile, [r, p[1]]);
        match self.kind {
            Kind::Rook => {
                // Five notches in the battlements.
                let n = 5.0;
                let a = p[2].atan2(p[0]);
                let k = ((a / std::f32::consts::TAU * n).floor() + 0.5) / n * std::f32::consts::TAU;
                let (c, s) = (k.cos(), k.sin());
                let (u, w) = (p[0] * c + p[2] * s, -p[0] * s + p[2] * c);
                let notch = sd_box([u - 0.25, p[1] - 0.95, w], [0.15, 0.1, 0.04], 0.005);
                d = d.max(-notch);
            }
            Kind::Bishop => {
                // The mitre's slit, slanting down to the right.
                let c = [0.0, 0.93, 0.0];
                let nrm = [0.7071, 0.7071, 0.0];
                let q = sub(p, c);
                let slab = dot(q, nrm).abs() - 0.016;
                d = d.max(-slab.max(-q[0] - 0.02));
            }
            Kind::Queen => {
                // A coronet of balls around the crown's rim.
                let a = p[2].atan2(p[0]);
                let n = 8.0;
                let k = (a / std::f32::consts::TAU * n).round() / n * std::f32::consts::TAU;
                let ball = [p[0] - 0.185 * k.cos(), p[1] - 1.215, p[2] - 0.185 * k.sin()];
                d = d.min(dot(ball, ball).sqrt() - 0.032);
            }
            Kind::King => {
                let q = sub(p, [0.0, 1.43, 0.0]);
                let upright = sd_box(q, [0.032, 0.115, 0.032], 0.008);
                let bar = sd_box(sub(q, [0.0, 0.02, 0.0]), [0.09, 0.03, 0.03], 0.008);
                d = d.min(upright).min(bar);
            }
            Kind::Knight => {
                let [fx, fz] = self.facing;
                let u = p[0] * fx + p[2] * fz;
                let w = -p[0] * fz + p[2] * fx;
                // Rounded extrusion, a little narrower at the muzzle.
                let round = 0.035;
                let half = 0.105 - 0.05 * smoothstep(0.1, 0.32, u);
                let d2 = sd_polygon(&self.head, [u, p[1]]) + round;
                let dz = w.abs() - half + round;
                let head = d2.max(dz).min(0.0) + (d2.max(0.0).powi(2) + dz.max(0.0).powi(2)).sqrt() - round;
                // Eyes.
                let eye = sub([u, p[1], w.abs()], [0.135, 0.88, half]);
                let head = head.max(-(dot(eye, eye).sqrt() - 0.022));
                d = d.min(head);
            }
            Kind::Pawn => {}
        }
        d
    }

    fn normal(&self, p: V3) -> V3 {
        let e = 0.0008;
        let k = [[1.0, -1.0, -1.0], [-1.0, -1.0, 1.0], [-1.0, 1.0, -1.0], [1.0, 1.0, 1.0f32]];
        let mut n = [0.0; 3];
        for v in k {
            n = add(n, mul(v, self.sdf(add(p, mul(v, e)))));
        }
        norm(n)
    }
}

/// Light from the front left, matching the shadows the animation casts.
pub const KEY: V3 = [-0.5, 0.9, -0.55];
const FILL: V3 = [0.8, 0.35, -0.3];
const RIM: V3 = [0.25, 0.55, 1.0];

/// Color (linear RGB) of what the ray from `eye` along `dir` hits.
fn trace(m: &Model, base: V3, eye: V3, dir: V3, white: bool) -> Option<V3> {
    // March inside the bounding cylinder's box only.
    let lo = [base[0] - m.radius, 0.0, base[2] - m.radius];
    let hi = [base[0] + m.radius, m.height, base[2] + m.radius];
    let (mut t0, mut t1) = (0.0f32, f32::MAX);
    for k in 0..3 {
        let inv = 1.0 / dir[k];
        let (a, b) = ((lo[k] - eye[k]) * inv, (hi[k] - eye[k]) * inv);
        t0 = t0.max(a.min(b));
        t1 = t1.min(a.max(b));
    }
    if t0 > t1 {
        return None;
    }
    let mut t = t0;
    let mut hit = None;
    for _ in 0..200 {
        let p = sub(add(eye, mul(dir, t)), base);
        let d = m.sdf(p);
        if d < 0.0003 {
            hit = Some(p);
            break;
        }
        t += d * 0.8;
        if t > t1 {
            break;
        }
    }
    let p = hit?;
    let n = m.normal(p);
    let v = mul(dir, -1.0);

    // Soft shadow from the key light, and ambient occlusion.
    let l = norm(KEY);
    let mut shadow: f32 = 1.0;
    let mut s = 0.01;
    while s < 1.6 {
        let d = m.sdf(add(p, add(mul(n, 0.002), mul(l, s))));
        shadow = shadow.min(10.0 * d / s);
        if shadow < 0.01 {
            break;
        }
        s += d.clamp(0.005, 0.08);
    }
    let shadow = shadow.clamp(0.0, 1.0);
    let mut ao: f32 = 1.0;
    for k in 1..=5 {
        let h = 0.012 * k as f32;
        ao -= (h - m.sdf(add(p, mul(n, h)))).max(0.0) * 2.2 / k as f32;
    }
    // Contact with the board.
    let ao = ao.clamp(0.0, 1.0) * (0.55 + 0.45 * smoothstep(0.0, 0.07, p[1]));

    let (albedo, ks, shine, env) =
        if white { ([0.74, 0.64, 0.48], 0.35, 50.0, 0.22) } else { ([0.022, 0.016, 0.014], 0.8, 90.0, 0.5) };
    let mut c = [0.0; 3];
    let fresnel = 0.04 + 0.96 * (1.0 - dot(n, v).max(0.0)).powi(5);
    for (dir, color, amount) in
        [(norm(KEY), [1.0, 0.95, 0.88], 1.1 * shadow), (norm(FILL), [0.75, 0.82, 1.0], 0.25), (norm(RIM), [1.0, 0.92, 0.8], 0.6)]
    {
        let diff = dot(n, dir).max(0.0);
        let h = norm(add(dir, v));
        let spec = ks * dot(n, h).max(0.0).powf(shine) * (0.3 + fresnel);
        for k in 0..3 {
            c[k] += color[k] * amount * (albedo[k] * diff + spec);
        }
    }
    // Sky above, warm board below, for ambient light and reflections.
    let sky = |d: V3| mix3([0.22, 0.14, 0.08], [0.85, 0.88, 0.95], smoothstep(-0.3, 0.6, d[1]));
    let amb = sky(n);
    let refl = sub(mul(n, 2.0 * dot(n, v)), v);
    let glint = env * fresnel.max(0.12) * smoothstep(0.2, 0.9, refl[1]);
    for k in 0..3 {
        c[k] += albedo[k] * amb[k] * 0.3 * ao + sky(refl)[k] * glint * ao;
    }
    Some(c)
}

fn to_srgb(c: f32) -> f32 {
    let c = 1.0 - (-c * 1.3).exp();
    c.max(0.0).powf(1.0 / 2.2)
}

const BAYER: [[f32; 4]; 4] = [[0.0, 8.0, 2.0, 10.0], [12.0, 4.0, 14.0, 6.0], [3.0, 11.0, 1.0, 9.0], [15.0, 7.0, 13.0, 5.0]];

struct Sprite {
    w: usize,
    h: usize,
    /// Where the base's center lands, in 1/16 px from the top-left corner.
    ax16: i32,
    ay16: i32,
    rgb: Vec<u16>,
    alpha: Vec<u8>,
}

fn render(kind: Kind, white: bool, rank: u8) -> Sprite {
    let view = View::new();
    let m = model(kind, white);
    let (_, z) = square_center(0, rank);
    let base = [0.0, 0.0, z];
    // Screen box of the bounding cylinder.
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for corner in 0..8 {
        let c = [
            if corner & 1 == 0 { -m.radius } else { m.radius },
            if corner & 2 == 0 { 0.0 } else { m.height },
            z + if corner & 4 == 0 { -m.radius } else { m.radius },
        ];
        let (sx, sy, _) = view.project(c);
        (x0, y0, x1, y1) = (x0.min(sx), y0.min(sy), x1.max(sx), y1.max(sy));
    }
    let (x0, y0) = (x0.floor() as i32 - 1, y0.floor() as i32 - 1);
    let (w, h) = ((x1.ceil() as i32 + 1 - x0) as usize, (y1.ceil() as i32 + 1 - y0) as usize);

    let sample = |sx: f32, sy: f32| trace(&m, base, EYE, view.ray(sx, sy), white);
    // One ray per pixel center to find the silhouette, then more where it
    // matters: 2×2 inside, 5×5 along edges.
    let centers: Vec<Option<V3>> =
        (0..w * h).map(|i| sample((x0 + (i % w) as i32) as f32 + 0.5, (y0 + (i / w) as i32) as f32 + 0.5)).collect();
    let mut rgb = vec![0u16; w * h];
    let mut alpha = vec![0u8; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut hits = 0;
            for (dx, dy) in [(-1, -1), (0, -1), (1, -1), (-1, 0), (0, 0), (1, 0), (-1, 1), (0, 1), (1, 1)] {
                let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                if nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < h && centers[ny as usize * w + nx as usize].is_some() {
                    hits += 1;
                }
            }
            if hits == 0 {
                continue;
            }
            let n = if hits == 9 { 2 } else { 5 };
            let (mut sum, mut count) = ([0.0f32; 3], 0);
            for j in 0..n {
                for i in 0..n {
                    let sx = (x0 + x as i32) as f32 + (i as f32 + 0.5) / n as f32;
                    let sy = (y0 + y as i32) as f32 + (j as f32 + 0.5) / n as f32;
                    if let Some(c) = sample(sx, sy) {
                        sum = add(sum, c);
                        count += 1;
                    }
                }
            }
            if count == 0 {
                continue;
            }
            let c = mul(sum, 1.0 / count as f32);
            let dither = (BAYER[y & 3][x & 3] + 0.5) / 16.0;
            let q = |v: f32, max: f32| ((to_srgb(v) * max + dither).floor()).clamp(0.0, max) as u16;
            rgb[y * w + x] = q(c[0], 31.0) << 11 | q(c[1], 63.0) << 5 | q(c[2], 31.0);
            alpha[y * w + x] = (count as f32 * 255.0 / (n * n) as f32).round() as u8;
        }
    }
    let (bx, by, _) = view.project(base);
    Sprite {
        w,
        h,
        ax16: ((bx - x0 as f32) * 16.0).round() as i32,
        ay16: ((by - y0 as f32) * 16.0).round() as i32,
        rgb,
        alpha,
    }
}

fn hash(parts: &[&[u8]]) -> u64 {
    parts.iter().flat_map(|p| p.iter()).fold(0xcbf2_9ce4_8422_2325u64, |h, &b| (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3))
}

/// Sprites in [kind][color][rank] order (color 0 = white).
fn all_sprites(key: u64, cache: &Path) -> Vec<Sprite> {
    if let Some(s) = load(cache, key) {
        return s;
    }
    let jobs: Vec<(Kind, bool, u8)> =
        KINDS.iter().flat_map(|&k| [true, false].into_iter().flat_map(move |white| (0..8).map(move |r| (k, white, r)))).collect();
    let next = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    let mut done: Vec<(usize, Sprite)> = std::thread::scope(|s| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                s.spawn(|| {
                    let mut out = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(&(k, white, r)) = jobs.get(i) else { break };
                        out.push((i, render(k, white, r)));
                    }
                    out
                })
            })
            .collect();
        workers.into_iter().flat_map(|w| w.join().unwrap()).collect()
    });
    done.sort_by_key(|(i, _)| *i);
    let sprites: Vec<Sprite> = done.into_iter().map(|(_, s)| s).collect();
    save(cache, key, &sprites);
    sprites
}

fn save(path: &Path, key: u64, sprites: &[Sprite]) {
    let mut b = key.to_le_bytes().to_vec();
    for s in sprites {
        for v in [s.w as i32, s.h as i32, s.ax16, s.ay16] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        b.extend(s.rgb.iter().flat_map(|c| c.to_le_bytes()));
        b.extend_from_slice(&s.alpha);
    }
    let _ = std::fs::write(path, b);
}

fn load(path: &Path, key: u64) -> Option<Vec<Sprite>> {
    let b = std::fs::read(path).ok()?;
    if b.get(..8)? != key.to_le_bytes() {
        return None;
    }
    let mut at = 8;
    let mut take = |n: usize| -> Option<&[u8]> {
        let s = b.get(at..at + n)?;
        at += n;
        Some(s)
    };
    let mut out = Vec::new();
    for _ in 0..KINDS.len() * 16 {
        let mut word = || Some(i32::from_le_bytes(take(4)?.try_into().ok()?));
        let (w, h, ax16, ay16) = (word()? as usize, word()? as usize, word()?, word()?);
        let n = w * h;
        let rgb = take(2 * n)?.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let alpha = take(n)?.to_vec();
        out.push(Sprite { w, h, ax16, ay16, rgb, alpha });
    }
    Some(out)
}

pub fn generate(manifest_dir: &Path, out_dir: &Path, pack: &mut Pack) {
    let me = manifest_dir.join("build_support/chess.rs");
    let view = manifest_dir.join("src/widget/anim/chess/view.rs");
    println!("cargo:rerun-if-changed={}", me.display());
    println!("cargo:rerun-if-changed={}", view.display());
    let key = hash(&[&std::fs::read(&me).unwrap(), &std::fs::read(&view).unwrap()]);
    let sprites = all_sprites(key, &out_dir.join("chess-cache.bin"));

    let mut src = String::new();
    writeln!(src, "/// A pre-rendered piece; see `build_support/chess.rs`.").unwrap();
    writeln!(src, "pub struct Sprite {{ pub w: u16, pub h: u16, pub ax16: i32, pub ay16: i32, pub data: crate::assets::Blob }}").unwrap();
    writeln!(src, "/// Key light direction the pieces were lit from (x, y, z).").unwrap();
    writeln!(src, "pub const KEY: [f32; 3] = {:?};", KEY).unwrap();
    writeln!(src, "/// [kind (pawn, knight, bishop, rook, queen, king)][white, black][rank 0-7]").unwrap();
    writeln!(src, "pub static PIECES: [[[Sprite; 8]; 2]; 6] = [").unwrap();
    for kind in sprites.chunks(16) {
        writeln!(src, "  [").unwrap();
        for color in kind.chunks(8) {
            write!(src, "    [").unwrap();
            for s in color {
                let mut bytes: Vec<u8> = s.rgb.iter().flat_map(|c| c.to_le_bytes()).collect();
                bytes.extend_from_slice(&s.alpha);
                let blob = pack.add(&bytes);
                write!(src, "Sprite {{ w: {}, h: {}, ax16: {}, ay16: {}, data: {blob} }}, ", s.w, s.h, s.ax16, s.ay16).unwrap();
            }
            writeln!(src, "],").unwrap();
        }
        writeln!(src, "  ],").unwrap();
    }
    writeln!(src, "];").unwrap();
    std::fs::write(out_dir.join("chess.rs"), src).unwrap();
}
