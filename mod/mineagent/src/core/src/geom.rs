//! Vectors, block positions, boxes and view angles in Minecraft's conventions
//! (yaw 0 = +Z/south, 90 = -X/west; pitch -90 up, +90 down).

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Vec3 {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl Vec3 {
    pub const ZERO: Vec3 = Vec3 { x: 0.0, y: 0.0, z: 0.0 };
    pub const fn new(x: f64, y: f64, z: f64) -> Self {
        Vec3 { x, y, z }
    }
    pub fn from_arr(a: [f64; 3]) -> Self {
        Vec3::new(a[0], a[1], a[2])
    }
    pub fn arr(self) -> [f64; 3] {
        [self.x, self.y, self.z]
    }
    pub fn add(self, o: Vec3) -> Vec3 {
        Vec3::new(self.x + o.x, self.y + o.y, self.z + o.z)
    }
    pub fn sub(self, o: Vec3) -> Vec3 {
        Vec3::new(self.x - o.x, self.y - o.y, self.z - o.z)
    }
    pub fn scale(self, k: f64) -> Vec3 {
        Vec3::new(self.x * k, self.y * k, self.z * k)
    }
    pub fn dot(self, o: Vec3) -> f64 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }
    pub fn length_sqr(self) -> f64 {
        self.dot(self)
    }
    pub fn length(self) -> f64 {
        self.length_sqr().sqrt()
    }
    pub fn horizontal(self) -> Vec3 {
        Vec3::new(self.x, 0.0, self.z)
    }
    pub fn horizontal_length(self) -> f64 {
        (self.x * self.x + self.z * self.z).sqrt()
    }
    pub fn distance(self, o: Vec3) -> f64 {
        self.sub(o).length()
    }
    pub fn distance_sqr(self, o: Vec3) -> f64 {
        self.sub(o).length_sqr()
    }
    pub fn normalize(self) -> Vec3 {
        let l = self.length();
        if l < 1e-9 { Vec3::ZERO } else { self.scale(1.0 / l) }
    }
    pub fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite() && self.z.is_finite()
    }
    pub fn block(self) -> BlockPos {
        BlockPos::new(self.x.floor() as i32, self.y.floor() as i32, self.z.floor() as i32)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct BlockPos {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

impl BlockPos {
    pub const fn new(x: i32, y: i32, z: i32) -> Self {
        BlockPos { x, y, z }
    }
    pub fn from_arr(a: [i32; 3]) -> Self {
        BlockPos::new(a[0], a[1], a[2])
    }
    pub fn arr(self) -> [i32; 3] {
        [self.x, self.y, self.z]
    }
    pub fn offset(self, dx: i32, dy: i32, dz: i32) -> BlockPos {
        BlockPos::new(self.x + dx, self.y + dy, self.z + dz)
    }
    pub fn up(self) -> BlockPos {
        self.offset(0, 1, 0)
    }
    pub fn down(self) -> BlockPos {
        self.offset(0, -1, 0)
    }
    pub fn center(self) -> Vec3 {
        Vec3::new(self.x as f64 + 0.5, self.y as f64 + 0.5, self.z as f64 + 0.5)
    }
    pub fn bottom_center(self) -> Vec3 {
        Vec3::new(self.x as f64 + 0.5, self.y as f64, self.z as f64 + 0.5)
    }
    pub fn manhattan(self, o: BlockPos) -> i32 {
        (self.x - o.x).abs() + (self.y - o.y).abs() + (self.z - o.z).abs()
    }
    pub fn dist_sqr(self, o: BlockPos) -> i64 {
        let (dx, dy, dz) = ((self.x - o.x) as i64, (self.y - o.y) as i64, (self.z - o.z) as i64);
        dx * dx + dy * dy + dz * dz
    }
    pub fn short(self) -> String {
        format!("{}, {}, {}", self.x, self.y, self.z)
    }
}

/// Axis-aligned box, min corner inclusive.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aabb {
    pub min: Vec3,
    pub max: Vec3,
}

impl Aabb {
    pub fn new(min: Vec3, max: Vec3) -> Self {
        Aabb { min, max }
    }
    /// A standing entity box: `width` wide, `height` tall, feet at `pos`.
    pub fn entity(pos: Vec3, width: f64, height: f64) -> Self {
        let h = width / 2.0;
        Aabb::new(Vec3::new(pos.x - h, pos.y, pos.z - h), Vec3::new(pos.x + h, pos.y + height, pos.z + h))
    }
    pub fn block(p: BlockPos) -> Self {
        let min = Vec3::new(p.x as f64, p.y as f64, p.z as f64);
        Aabb::new(min, min.add(Vec3::new(1.0, 1.0, 1.0)))
    }
    pub fn size(&self) -> Vec3 {
        self.max.sub(self.min)
    }
    pub fn center(&self) -> Vec3 {
        self.min.add(self.max).scale(0.5)
    }
    pub fn clamp(&self, p: Vec3) -> Vec3 {
        Vec3::new(
            p.x.clamp(self.min.x, self.max.x),
            p.y.clamp(self.min.y, self.max.y),
            p.z.clamp(self.min.z, self.max.z),
        )
    }
    pub fn intersects(&self, o: &Aabb) -> bool {
        self.min.x < o.max.x
            && self.max.x > o.min.x
            && self.min.y < o.max.y
            && self.max.y > o.min.y
            && self.min.z < o.max.z
            && self.max.z > o.min.z
    }
    /// Squared distance from a point to the nearest point of the box.
    pub fn distance_sqr(&self, p: Vec3) -> f64 {
        p.distance_sqr(self.clamp(p))
    }
    /// Distance along a unit `dir` from `origin` to where the ray enters the box, if it does.
    pub fn ray_hit(&self, origin: Vec3, dir: Vec3) -> Option<f64> {
        let (mut near, mut far) = (0.0f64, f64::INFINITY);
        for (o, d, lo, hi) in [(origin.x, dir.x, self.min.x, self.max.x), (origin.y, dir.y, self.min.y, self.max.y), (origin.z, dir.z, self.min.z, self.max.z)] {
            if d.abs() < 1e-9 {
                if o < lo || o > hi {
                    return None;
                }
                continue;
            }
            let (a, b) = ((lo - o) / d, (hi - o) / d);
            near = near.max(a.min(b));
            far = far.min(a.max(b));
            if near > far {
                return None;
            }
        }
        Some(near)
    }
}

/// Yaw/pitch (degrees) to look from `from` at `to`.
pub fn look_angles(from: Vec3, to: Vec3) -> (f32, f32) {
    let d = to.sub(from);
    let h = d.horizontal_length();
    let yaw = (-d.x).atan2(d.z).to_degrees();
    let pitch = (-d.y).atan2(h).to_degrees();
    (yaw as f32, pitch.clamp(-90.0, 90.0) as f32)
}

/// Unit view vector for yaw/pitch.
pub fn view_vector(yaw: f32, pitch: f32) -> Vec3 {
    let (y, p) = ((yaw as f64).to_radians(), (pitch as f64).to_radians());
    Vec3::new(-y.sin() * p.cos(), -p.sin(), y.cos() * p.cos())
}

/// Wrap degrees into (-180, 180].
pub fn wrap_degrees(mut a: f32) -> f32 {
    a %= 360.0;
    if a > 180.0 {
        a -= 360.0;
    } else if a <= -180.0 {
        a += 360.0;
    }
    a
}

/// Turn `current` toward `target` by at most `max_step` degrees (shortest way round).
pub fn approach_angle(current: f32, target: f32, max_step: f32) -> f32 {
    let d = wrap_degrees(target - current);
    current + d.clamp(-max_step, max_step)
}

/// Horizontal yaw of a direction vector.
pub fn yaw_of(d: Vec3) -> f32 {
    ((-d.x).atan2(d.z).to_degrees()) as f32
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn angles_match_minecraft() {
        let (yaw, pitch) = look_angles(Vec3::ZERO, Vec3::new(0.0, 0.0, 1.0));
        assert!(yaw.abs() < 1e-4 && pitch.abs() < 1e-4);
        let (yaw, _) = look_angles(Vec3::ZERO, Vec3::new(-1.0, 0.0, 0.0));
        assert!((yaw - 90.0).abs() < 1e-4);
        let (_, pitch) = look_angles(Vec3::ZERO, Vec3::new(0.0, -1.0, 0.0));
        assert!((pitch - 90.0).abs() < 1e-4);
        let v = view_vector(90.0, 0.0);
        assert!((v.x + 1.0).abs() < 1e-9);
    }
    #[test]
    fn approach_wraps() {
        assert_eq!(approach_angle(170.0, -170.0, 5.0), 175.0);
        assert_eq!(wrap_degrees(540.0), 180.0);
    }
    #[test]
    fn box_distance() {
        let b = Aabb::block(BlockPos::new(0, 0, 0));
        assert_eq!(b.distance_sqr(Vec3::new(0.5, 0.5, 0.5)), 0.0);
        assert!((b.distance_sqr(Vec3::new(3.0, 0.5, 0.5)) - 4.0).abs() < 1e-9);
    }
}

#[cfg(test)]
mod ray_tests {
    use super::*;

    #[test]
    fn ray_hit_enters_box_or_misses() {
        let b = Aabb::entity(Vec3::new(3.0, 0.0, 0.5), 0.6, 1.95);
        let eye = Vec3::new(0.0, 1.62, 0.5);
        let d = b.ray_hit(eye, Vec3::new(1.0, 0.0, 0.0)).unwrap();
        assert!((d - 2.7).abs() < 1e-9, "{d}");
        assert!(b.ray_hit(eye, Vec3::new(-1.0, 0.0, 0.0)).is_none());
        assert!(b.ray_hit(eye, Vec3::new(0.0, 1.0, 0.0)).is_none());
        assert_eq!(b.ray_hit(Vec3::new(3.0, 1.0, 0.5), Vec3::new(1.0, 0.0, 0.0)), Some(0.0));
    }
}
