//! Spring animation. Springs can change target mid-flight without a jump.

#[derive(Clone, Copy, Debug)]
pub struct Spring {
    pub value: f32,
    pub target: f32,
    velocity: f32,
    stiffness: f32,
    damping: f32,
}

impl Spring {
    /// `bounce`: 0 = settles straight, towards 1 = more overshoot.
    pub fn new(value: f32, stiffness: f32, bounce: f32) -> Self {
        let damping = 2.0 * stiffness.sqrt() * (1.0 - bounce);
        Self { value, target: value, velocity: 0.0, stiffness, damping }
    }

    pub fn snap(&mut self, value: f32) {
        (self.value, self.target, self.velocity) = (value, value, 0.0);
    }

    pub fn set_stiffness(&mut self, stiffness: f32, bounce: f32) {
        self.stiffness = stiffness;
        self.damping = 2.0 * stiffness.sqrt() * (1.0 - bounce);
    }

    /// Advance by `dt` seconds. `epsilon` is the distance that counts as arrived.
    /// Returns whether it was still moving.
    pub fn step(&mut self, dt: f32, epsilon: f32) -> bool {
        if self.value == self.target && self.velocity == 0.0 {
            return false;
        }
        // Small fixed steps keep stiff springs stable after a slow frame.
        let dt = dt.min(0.064);
        let n = (dt / 0.004).ceil().max(1.0);
        let h = dt / n;
        for _ in 0..n as u32 {
            let a = (self.target - self.value) * self.stiffness - self.velocity * self.damping;
            self.velocity += a * h;
            self.value += self.velocity * h;
        }
        if (self.target - self.value).abs() < epsilon && self.velocity.abs() < epsilon * 20.0 {
            self.snap(self.target);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settles_exactly_and_then_rests() {
        for dt in [1.0 / 240.0, 1.0 / 60.0, 0.2] {
            let mut s = Spring::new(0.0, 420.0, 0.3);
            s.target = 100.0;
            let steps = (0..2000).take_while(|_| s.step(dt, 0.05)).count();
            assert!(steps < 2000, "never settles at dt={dt}");
            assert_eq!(s.value, 100.0);
            assert!(!s.step(dt, 0.05));
        }
    }
}
