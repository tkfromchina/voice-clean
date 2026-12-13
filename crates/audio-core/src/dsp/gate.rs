/// Smooth Noise Gate with hysteresis, hold time, and Attack/Release smoothing.
/// Prevents chattering and syllable clipping while suppressing steady room noise.
#[derive(Debug, Clone)]
pub struct NoiseGate {
    open_threshold_lin: f32,
    close_threshold_lin: f32,
    attack_coeff: f32,
    release_coeff: f32,
    env_attack: f32,
    env_release: f32,
    hold_samples: usize,
    hold_counter: usize,
    is_open: bool,
    envelope: f32,
    gain: f32,
    floor_gain: f32,
}

impl NoiseGate {
    pub fn new(sample_rate: f32, threshold_db: f32) -> Self {
        let sr = sample_rate.max(8000.0);
        let mut gate = Self {
            open_threshold_lin: db_to_lin(threshold_db),
            close_threshold_lin: db_to_lin(threshold_db - 6.0),
            attack_coeff: time_to_coeff(sr, 0.005),  // 5 ms smooth open
            release_coeff: time_to_coeff(sr, 0.080), // 80 ms smooth close
            env_attack: time_to_coeff(sr, 0.002),
            env_release: time_to_coeff(sr, 0.050),
            hold_samples: (sr * 0.040) as usize,     // 40 ms hold
            hold_counter: 0,
            is_open: false,
            envelope: 0.0,
            gain: 0.0,
            floor_gain: db_to_lin(-50.0),
        };
        gate.set_threshold_db(threshold_db);
        gate
    }

    pub fn set_threshold_db(&mut self, threshold_db: f32) {
        let clamped = threshold_db.clamp(-80.0, -5.0);
        self.open_threshold_lin = db_to_lin(clamped);
        // 6 dB hysteresis prevents chatter near threshold
        self.close_threshold_lin = db_to_lin((clamped - 6.0).max(-86.0));
    }

    pub fn reset(&mut self) {
        self.hold_counter = 0;
        self.is_open = false;
        self.envelope = 0.0;
        self.gain = self.floor_gain;
    }

    #[inline]
    pub fn process_sample(&mut self, x: f32) -> f32 {
        let level = x.abs();
        if level > self.envelope {
            self.envelope = self.env_attack * self.envelope + (1.0 - self.env_attack) * level;
        } else {
            self.envelope = self.env_release * self.envelope + (1.0 - self.env_release) * level;
        }

        if self.is_open {
            if self.envelope >= self.close_threshold_lin {
                self.hold_counter = self.hold_samples;
            } else if self.hold_counter > 0 {
                self.hold_counter -= 1;
            } else {
                self.is_open = false;
            }
        } else if self.envelope >= self.open_threshold_lin {
            self.is_open = true;
            self.hold_counter = self.hold_samples;
        }

        let target_gain = if self.is_open { 1.0 } else { self.floor_gain };
        let coeff = if target_gain > self.gain {
            self.attack_coeff
        } else {
            self.release_coeff
        };
        self.gain = coeff * self.gain + (1.0 - coeff) * target_gain;

        x * self.gain
    }
}

#[inline]
fn db_to_lin(db: f32) -> f32 {
    10.0f32.powf(db / 20.0)
}

#[inline]
fn time_to_coeff(sample_rate: f32, time_secs: f32) -> f32 {
    (-1.0 / (sample_rate * time_secs.max(1e-4))).exp()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suppresses_quiet_noise_and_opens_for_speech() {
        let sr = 48_000.0;
        let mut gate = NoiseGate::new(sr, -35.0);

        // Low noise (-55 dBFS) should stay attenuated
        let noise_amp = db_to_lin(-55.0);
        let mut last_quiet = 0.0f32;
        for _ in 0..4800 {
            last_quiet = gate.process_sample(noise_amp);
        }
        assert!(last_quiet < noise_amp * 0.1);

        // Loud voice (-12 dBFS) should open the gate smoothly
        let voice_amp = db_to_lin(-12.0);
        let mut last_loud = 0.0f32;
        for _ in 0..4800 {
            last_loud = gate.process_sample(voice_amp);
        }
        assert!(last_loud > voice_amp * 0.9);
    }
}
