use std::f32::consts::PI;

/// Second-order Butterworth High-Pass Filter (Direct Form II Transposed).
/// Zero heap allocations; safe for real-time audio callbacks.
#[derive(Debug, Clone)]
pub struct ButterworthHpf {
    sample_rate: f32,
    cutoff_hz: f32,
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl ButterworthHpf {
    pub fn new(sample_rate: f32, cutoff_hz: f32) -> Self {
        let mut hpf = Self {
            sample_rate: sample_rate.max(8000.0),
            cutoff_hz: cutoff_hz.clamp(20.0, 500.0),
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1: 0.0,
            z2: 0.0,
        };
        hpf.recompute();
        hpf
    }

    pub fn set_cutoff(&mut self, cutoff_hz: f32) {
        let clamped = cutoff_hz.clamp(20.0, 500.0);
        if (self.cutoff_hz - clamped).abs() > 0.01 {
            self.cutoff_hz = clamped;
            self.recompute();
        }
    }

    pub fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }

    fn recompute(&mut self) {
        let omega = 2.0 * PI * self.cutoff_hz / self.sample_rate;
        let cos_w = omega.cos();
        let sin_w = omega.sin();
        // Butterworth Q = 1 / sqrt(2)
        let alpha = sin_w / std::f32::consts::SQRT_2;

        let b0 = (1.0 + cos_w) * 0.5;
        let b1 = -(1.0 + cos_w);
        let b2 = (1.0 + cos_w) * 0.5;
        let a0 = 1.0 + alpha;
        let a1 = -2.0 * cos_w;
        let a2 = 1.0 - alpha;

        self.b0 = b0 / a0;
        self.b1 = b1 / a0;
        self.b2 = b2 / a0;
        self.a1 = a1 / a0;
        self.a2 = a2 / a0;
    }

    #[inline]
    pub fn process_sample(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attenuates_50hz_hum_and_preserves_1khz_voice() {
        let sr = 48_000.0;
        let mut hpf = ButterworthHpf::new(sr, 80.0);

        let mut rms_50_in = 0.0f32;
        let mut rms_50_out = 0.0f32;
        for i in 0..48_000 {
            let s = (2.0 * PI * 50.0 * i as f32 / sr).sin();
            let y = hpf.process_sample(s);
            if i >= 4800 {
                rms_50_in += s * s;
                rms_50_out += y * y;
            }
        }
        let atten_50_db = 10.0 * (rms_50_out / rms_50_in).log10();
        assert!(
            atten_50_db < -6.0,
            "Expected >6 dB attenuation at 50Hz, got {atten_50_db:.2} dB"
        );

        hpf.reset();
        let mut rms_1k_in = 0.0f32;
        let mut rms_1k_out = 0.0f32;
        for i in 0..48_000 {
            let s = (2.0 * PI * 1000.0 * i as f32 / sr).sin();
            let y = hpf.process_sample(s);
            if i >= 4800 {
                rms_1k_in += s * s;
                rms_1k_out += y * y;
            }
        }
        let gain_1k_db = 10.0 * (rms_1k_out / rms_1k_in).log10();
        assert!(
            gain_1k_db.abs() < 0.2,
            "Expected near-unity gain at 1kHz, got {gain_1k_db:.2} dB"
        );
    }
}
