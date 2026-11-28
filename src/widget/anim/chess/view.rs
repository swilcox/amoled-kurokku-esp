//! The chess animation's camera. Shared with `build_support/chess.rs`,
//! which renders the pieces from exactly this viewpoint, so keep it free of
//! `crate::` paths.
//!
//! World units are board squares: x runs along the ranks (file a at
//! x = -3.5), z along the files (rank 1 at z = -3.5, White's side, nearest
//! the camera), y up from the board's surface. The camera sits behind
//! White, has no yaw or roll, and looks down at the board's center.

/// Camera position and the point it looks at.
pub const EYE: [f32; 3] = [0.0, 14.0, -11.5];
pub const TARGET: [f32; 3] = [0.0, 0.0, 0.0];
/// Focal length (pixels) and the screen point the target lands on.
pub const FOCAL: f32 = 804.0;
pub const CX: f32 = 240.0;
pub const CY: f32 = 250.0;

/// Board: half the playing area, the frame around it, and its thickness.
pub const HALF: f32 = 4.0;
pub const FRAME: f32 = 0.45;
pub const THICK: f32 = 0.25;

/// Board coordinates of square (file, rank), 0-based.
pub fn square_center(file: u8, rank: u8) -> (f32, f32) {
    (file as f32 - 3.5, rank as f32 - 3.5)
}

#[derive(Clone, Copy, Debug)]
pub struct View {
    /// Forward and up unit vectors in the y/z plane (right is +x).
    fwd: [f32; 2],
    up: [f32; 2],
}

impl Default for View {
    fn default() -> Self {
        Self::new()
    }
}

impl View {
    pub fn new() -> Self {
        let (fy, fz) = (TARGET[1] - EYE[1], TARGET[2] - EYE[2]);
        let n = (fy * fy + fz * fz).sqrt();
        let (fy, fz) = (fy / n, fz / n);
        Self { fwd: [fy, fz], up: [fz, -fy] }
    }

    /// Depth along the view axis of world point (_, y, z).
    pub fn depth(&self, y: f32, z: f32) -> f32 {
        (y - EYE[1]) * self.fwd[0] + (z - EYE[2]) * self.fwd[1]
    }

    /// Screen position (pixel-center coordinates: pixel i spans i..i+1) and
    /// depth of a world point.
    pub fn project(&self, p: [f32; 3]) -> (f32, f32, f32) {
        let (dy, dz) = (p[1] - EYE[1], p[2] - EYE[2]);
        let zc = dy * self.fwd[0] + dz * self.fwd[1];
        let yc = dy * self.up[0] + dz * self.up[1];
        (CX + FOCAL * (p[0] - EYE[0]) / zc, CY - FOCAL * yc / zc, zc)
    }

    /// Unit direction (world) of the ray through screen point (sx, sy).
    pub fn ray(&self, sx: f32, sy: f32) -> [f32; 3] {
        let (u, v) = ((sx - CX) / FOCAL, (CY - sy) / FOCAL);
        let d = [u, self.fwd[0] + v * self.up[0], self.fwd[1] + v * self.up[1]];
        let n = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        [d[0] / n, d[1] / n, d[2] / n]
    }

    /// Where the ray through (sx, sy) meets the horizontal plane at height
    /// `y`: world (x, z), or None if it never does.
    pub fn on_plane(&self, sx: f32, sy: f32, y: f32) -> Option<(f32, f32)> {
        let d = self.ray(sx, sy);
        if d[1].abs() < 1e-6 {
            return None;
        }
        let t = (y - EYE[1]) / d[1];
        (t > 0.0).then(|| (EYE[0] + t * d[0], EYE[2] + t * d[2]))
    }

    /// Where the ray through (sx, sy) meets the vertical plane at depth
    /// `z`: world (x, y).
    pub fn on_wall(&self, sx: f32, sy: f32, z: f32) -> Option<(f32, f32)> {
        let d = self.ray(sx, sy);
        if d[2].abs() < 1e-6 {
            return None;
        }
        let t = (z - EYE[2]) / d[2];
        (t > 0.0).then(|| (EYE[0] + t * d[0], EYE[1] + t * d[1]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rays_round_trip_through_projection() {
        let v = View::new();
        let p = [1.25, 0.7, -2.0];
        let (sx, sy, _) = v.project(p);
        let (x, z) = v.on_plane(sx, sy, 0.7).unwrap();
        assert!((x - p[0]).abs() < 1e-3 && (z - p[2]).abs() < 1e-3);
        let (x, y) = v.on_wall(sx, sy, -2.0).unwrap();
        assert!((x - p[0]).abs() < 1e-3 && (y - p[1]).abs() < 1e-3);
    }

    #[test]
    fn board_fits_the_screen() {
        let v = View::new();
        let e = HALF + FRAME;
        let (l, front, _) = v.project([-e, -THICK, -e]);
        let (_, back, _) = v.project([0.0, 0.0, e]);
        assert!(l >= 0.0 && front < 480.0 && back > 100.0, "{l} {front} {back}");
    }
}
