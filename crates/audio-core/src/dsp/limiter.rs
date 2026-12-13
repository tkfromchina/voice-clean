/// Anti-clipping Limiter: soft-clip knee + envelope gain reduction + strict hard ceiling at -1.5 dBFS.
/// Guarantees |y| <= ceiling_lin (0.841395 for -1.5 dBFS) for every output sample.
#[derive(Debug, Clone)]
pub struct HardLimiter {
    ceiling_lin: f32,
    soft_knee_start: f32,
    attack_coeff: f32,
    release_coeff: f32,
    gain: f32,
}

impl HardLimiter {
    /// Default ceiling: -1.5 dBFS (≈ 0.841395 linear).
    pub const DEFAULT_CEILING_DB: f32 = -1.5;

    pub fn new(sample_rate: f32, ceiling_db: f32) -> Self {
        let sr = sample_rate.max(8000.0);
        let ceiling_lin = 10.0f32.powf(ceiling_db.min(-0.1) / 20.0);
        Self {
            ceiling_lin,
            soft_knee_start: ceiling_lin * 0.78,
            attack_coeff: (-1.0 / (sr * 0.0005)).exp(), // 0.5 ms fast attack
            release_coeff: (-1.0 / (sr * 0.060)).exp(), // 60 ms smooth release
            gain: 1.0,
        }
    }

    pub fn ceiling_lin(&self) -> f32 {
        self.ceiling_lin
    }

    pub fn reset(&mut self) {
        self.gain = 1.0;
    }

    #[inline]
    pub fn process_sample(&mut self, x: f32) -> f32 {
        let abs_x = x.abs();
        let desired_gain = if abs_x > self.ceiling_lin {
            self.ceiling_lin / abs_x
        } else {
            1.0
        };

        let coeff = if desired_gain < self.gain {
            self.attack_coeff
        } else {
            self.release_coeff
        };
        self.gain = coeff * self.gain + (1.0 - coeff) * desired_gain;

        let scaled = x * self.gain;

        // Soft saturation knee between soft_knee_start and ceiling_lin, then strict hard ceiling
        let abs_s = scaled.abs();
        let shaped = if abs_s > self.soft_knee_start {
            let range = (self.ceiling_lin - self.soft_knee_start).max(1e-5);
            let excess = (abs_s - self.soft_knee_start) / range;
            let saturated = self.soft_knee_start + range * excess.tanh();
            saturated.copysign(scaled)
        } else {
            scaled
        };

        shaped.clamp(-self.ceiling_lin, self.ceiling_lin)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strictly_enforces_minus_1_5_dbfs_ceiling() {
        let mut limiter = HardLimiter::new(48_000.0, HardLimiter::DEFAULT_CEILING_DB);
        let ceiling = limiter.ceiling_lin();
        for &sample in &[0.0, 0.5, 0.95, 1.5, -2.0, 4.0, -3.5, 0.2] {
            let y = limiter.process_sample(sample);
            assert!(
                y.abs() <= ceiling + 1e-6,
                "Limiter exceeded -1.5 dBFS ceiling: |{y}| > {ceiling}"
            );
        }
    }
}
