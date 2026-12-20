use std::f64::consts::TAU;

pub const PADDING: f32 = 12.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn contains(self, point: [f32; 2]) -> bool {
        point[0] >= self.x
            && point[0] < self.x + self.w
            && point[1] >= self.y
            && point[1] < self.y + self.h
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Shape {
    pub rect: Rect,
    pub radius: f32,
    pub notch: bool,
}

impl Shape {
    pub fn distance(self, point: [f32; 2]) -> f32 {
        let Rect { x, y, w, h } = self.rect;
        let r = self.radius.min(w.min(h) / 2.0);
        let a = (point[0] - x - w / 2.0).abs() - w / 2.0 + r;
        // Extend the rounded field above the screen edge to leave the upper corners square.
        let extension = if self.notch { r } else { 0.0 };
        let b = (point[1] - y - (h - extension) / 2.0).abs() - (h + extension) / 2.0 + r;
        let u = a.max(0.0).powi(2);
        let v = b.max(0.0).powi(2);
        let d = (u * u + v * v).sqrt().sqrt() + a.max(b).min(0.0) - r;
        if self.notch { d.max(y - point[1]) } else { d }
    }

    pub fn contains(self, point: [f32; 2]) -> bool {
        self.distance(point) <= 0.0
    }

    // Whole logical cells only: each row's two outer corners bound the interior of this convex shape.
    pub fn region(self) -> Vec<[i32; 4]> {
        let Rect { x, y, w, h } = self.rect;
        let center = (x + w / 2.0).floor() as i32;
        let mut bands: Vec<[i32; 4]> = Vec::new();
        for row in y.ceil() as i32..(y + h).floor() as i32 {
            let inside = |col: i32| {
                self.contains([col as f32, row as f32])
                    && self.contains([col as f32, (row + 1) as f32])
            };
            let (mut left, mut mid) = (x.ceil() as i32, center);
            while left < mid {
                let pivot = (left + mid) / 2;
                if inside(pivot) {
                    mid = pivot;
                } else {
                    left = pivot + 1;
                }
            }
            let right = (2.0 * x + w - left as f32).floor() as i32;
            if right > left {
                if let Some(last) = bands
                    .last_mut()
                    .filter(|b| b[0] == left && b[2] == right - left)
                {
                    last[3] += 1;
                } else {
                    bands.push([left, row, right - left, 1]);
                }
            }
        }
        bands
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Spring {
    pub value: f64,
    pub velocity: f64,
    pub target: f64,
}

impl Spring {
    pub const fn at(value: f64) -> Self {
        Self {
            value,
            velocity: 0.0,
            target: value,
        }
    }

    pub fn settle(&mut self) {
        self.value = self.target;
        self.velocity = 0.0;
    }

    pub fn moving(self) -> bool {
        self.value != self.target || self.velocity != 0.0
    }

    pub fn advance(&mut self, dt: f64, period: f64, damping: f64) {
        let w = TAU / period;
        let z = damping * w;
        let x = self.value - self.target;
        let v = self.velocity;
        let d = z * z - w * w;
        let (c, s) = if d < -1e-8 {
            let q = (-d).sqrt();
            let envelope = (-z * dt).exp();
            (envelope * (q * dt).cos(), envelope * (q * dt).sin() / q)
        } else if d > 1e-8 {
            let q = d.sqrt();
            let slow = ((q - z) * dt).exp();
            let fast = ((-q - z) * dt).exp();
            ((slow + fast) / 2.0, (slow - fast) / (2.0 * q))
        } else {
            let envelope = (-z * dt).exp();
            (envelope, envelope * dt)
        };
        self.value = self.target + x * c + (v + z * x) * s;
        self.velocity = v * c - (z * v + w * w * x) * s;
    }
}

pub struct Motion {
    axes: [Spring; 3],
}

impl Motion {
    pub fn new(width: f32, height: f32) -> Self {
        Self {
            axes: [
                Spring::at(width.into()),
                Spring::at(height.into()),
                Spring::at(0.0),
            ],
        }
    }

    pub fn target(&mut self, width: f32, height: f32, open: bool, reduced: bool) {
        for (axis, target) in
            self.axes
                .iter_mut()
                .zip([width.into(), height.into(), f64::from(open)])
        {
            axis.target = target;
            if reduced {
                axis.settle();
            }
        }
    }

    pub fn advance(&mut self, dt: f64) {
        for axis in &mut self.axes {
            if dt > 1.0 {
                axis.settle();
            }
            if axis.moving() {
                axis.advance(dt, 0.38, 0.86);
                if (axis.value - axis.target).abs() < 0.005 && axis.velocity.abs() < 0.04 {
                    axis.settle();
                }
            }
        }
    }

    pub fn moving(&self) -> bool {
        self.axes.iter().any(|axis| axis.moving())
    }

    pub fn reveal(&self) -> f32 {
        self.axes[2].value.clamp(0.0, 1.0) as f32
    }

    pub fn shape(&self, size: [f32; 2], notch: bool) -> Shape {
        let w = (self.axes[0].value as f32).clamp(1.0, (size[0] - 2.0 * PADDING).max(1.0));
        let h = (self.axes[1].value as f32).clamp(1.0, (size[1] - 2.0 * PADDING).max(1.0));
        Shape {
            rect: Rect::new((size[0] - w) / 2.0, PADDING, w, h),
            notch,
            radius: h
                .mul_add((1.0 - self.reveal()) / 2.0, self.reveal() * 28.0)
                .min(w / 2.0),
        }
    }
}

pub fn pixels(logical: [u32; 2], scale: u32) -> [u32; 2] {
    logical.map(|extent| ((u64::from(extent) * u64::from(scale) + 60) / 120).max(1) as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notch_input_reaches_top_corners_but_keeps_rounded_lower_corners() {
        let motion = Motion::new(232.0, 32.0);
        let size = [468.0, 572.0];
        let notch = motion.shape(size, true);
        assert!(notch.contains([119.0, 12.5]));
        assert!(!motion.shape(size, false).contains([119.0, 12.5]));
        assert!(!notch.contains([119.0, 43.5]));
        assert!(!notch.contains([234.0, 11.5]));
        let first_band = notch.region()[0];
        assert_eq!(&first_band[..3], &[118, 12, 232]);
    }

    #[test]
    fn a04_partitions_and_reversals() {
        for damping in [0.62, 0.86, 1.0, 1.4] {
            let mut first = Spring::at(12.0);
            first.target = 440.0;
            first.advance(0.07, 0.38, damping);
            let initial = first;
            first.target = 60.0;
            assert_eq!(first.value, initial.value);
            assert_eq!(first.velocity, initial.velocity);
            let mut single = first;
            single.advance(0.5, 0.38, damping);
            for rate in [60, 120, 144, 240] {
                let mut spring = first;
                for _ in 0..rate / 2 {
                    spring.advance(1.0 / f64::from(rate), 0.38, damping);
                }
                assert!((spring.value - single.value).abs() < 1e-8);
                assert!((spring.velocity - single.velocity).abs() < 1e-8);
            }
            let mut irregular = first;
            for step in [0.013, 0.097, 0.006, 0.199, 0.185] {
                irregular.advance(step, 0.38, damping);
            }
            assert!((irregular.value - single.value).abs() < 1e-8);
        }
        let mut motion = Motion::new(232.0, 44.0);
        motion.target(440.0, 544.0, true, false);
        motion.advance(1.5);
        assert!(!motion.moving());
        motion.target(232.0, 44.0, false, true);
        assert_eq!(motion.reveal(), 0.0);
        assert!(!motion.moving());
    }

    #[test]
    fn a05_region_and_fractional_buffer() {
        let mut motion = Motion::new(232.0, 44.0);
        motion.target(440.0, 544.0, true, false);
        for _ in 0..48 {
            motion.advance(1.0 / 120.0);
            let shape = motion.shape([465.0, 568.0], false);
            let bands = shape.region();
            assert!(bands.iter().all(|&[x, y, w, h]| {
                [(x, y), (x + w, y), (x, y + h), (x + w, y + h)]
                    .into_iter()
                    .all(|(a, b)| shape.contains([a as f32, b as f32]))
            }));
            assert!(bands.iter().any(|&[x, y, w, h]| {
                Rect::new(x as f32, y as f32, w as f32, h as f32).contains([232.0, 22.0])
            }));
        }
        assert_eq!(
            [120, 150, 180, 240].map(|s| pixels([464, 568], s)[0]),
            [464, 580, 696, 928]
        );
    }
}
