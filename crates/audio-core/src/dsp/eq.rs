use serde::{Deserialize, Serialize};
use std::f32::consts::PI;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EqPreset {
    /// 自然原声 (Flat 0 / 0 / 0 dB)
    Natural,
    /// 通透播音 (+2.0 / +1.5 / +2.5 dB)
    Broadcast,
    /// 竞技清晰 (-2.5 / +3.5 / +2.0 dB)
    Esports,
    /// 自定义三段增益
    Custom,
}

impl EqPreset {
    pub fn gains_db(self) -> (f32, f32, f32) {
        match self {
            EqPreset::Natural => (0.0, 0.0, 0.0),
            EqPreset::Broadcast => (2.0, 1.5, 2.5),
            EqPreset::Esports => (-2.5, 3.5, 2.0),
            EqPreset::Custom => (0.0, 0.0, 0.0),
        }
    }
}

#[derive(Debug, Clone)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Biquad {
    fn bypass() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }

    fn set_low_shelf(&mut self, sr: f32, freq: f32, gain_db: f32) {
        if gain_db.abs() < 0.01 {
            self.set_unity();
            return;
        }
        let a = 10.0f32.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * freq / sr;
        let cos_w = w0.cos();
        let sin_w = w0.sin();
        let alpha = sin_w / 2.0 * ((a + 1.0 / a) * (1.0 / 0.707 - 1.0) + 2.0).max(0.0).sqrt();
        let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;

        let b0 = a * ((a + 1.0) - (a - 1.0) * cos_w + two_sqrt_a_alpha);
        let b1 = 2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w);
        let b2 = a * ((a + 1.0) - (a - 1.0) * cos_w - two_sqrt_a_alpha);
        let a0 = (a + 1.0) + (a - 1.0) * cos_w + two_sqrt_a_alpha;
        let a1 = -2.0 * ((a - 1.0) + (a + 1.0) * cos_w);
        let a2 = (a + 1.0) + (a - 1.0) * cos_w - two_sqrt_a_alpha;
        self.apply_norm(b0, b1, b2, a0, a1, a2);
    }

    fn set_peaking(&mut self, sr: f32, freq: f32, q: f32, gain_db: f32) {
        if gain_db.abs() < 0.01 {
            self.set_unity();
            return;
        }
        let a = 10.0f32.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * freq / sr;
        let cos_w = w0.cos();
        let sin_w = w0.sin();
        let alpha = sin_w / (2.0 * q);

        let b0 = 1.0 + alpha * a;
        let b1 = -2.0 * cos_w;
        let b2 = 1.0 - alpha * a;
        let a0 = 1.0 + alpha / a;
        let a1 = -2.0 * cos_w;
        let a2 = 1.0 - alpha / a;
        self.apply_norm(b0, b1, b2, a0, a1, a2);
    }

    fn set_high_shelf(&mut self, sr: f32, freq: f32, gain_db: f32) {
        if gain_db.abs() < 0.01 {
            self.set_unity();
            return;
        }
        let a = 10.0f32.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * freq / sr;
        let cos_w = w0.cos();
        let sin_w = w0.sin();
        let alpha = sin_w / 2.0 * ((a + 1.0 / a) * (1.0 / 0.707 - 1.0) + 2.0).max(0.0).sqrt();
        let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;

        let b0 = a * ((a + 1.0) + (a - 1.0) * cos_w + two_sqrt_a_alpha);
        let b1 = -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w);
        let b2 = a * ((a + 1.0) + (a - 1.0) * cos_w - two_sqrt_a_alpha);
        let a0 = (a + 1.0) - (a - 1.0) * cos_w + two_sqrt_a_alpha;
        let a1 = 2.0 * ((a - 1.0) - (a + 1.0) * cos_w);
        let a2 = (a + 1.0) - (a - 1.0) * cos_w - two_sqrt_a_alpha;
        self.apply_norm(b0, b1, b2, a0, a1, a2);
    }

    fn set_unity(&mut self) {
        self.b0 = 1.0;
        self.b1 = 0.0;
        self.b2 = 0.0;
        self.a1 = 0.0;
        self.a2 = 0.0;
    }

    fn apply_norm(&mut self, b0: f32, b1: f32, b2: f32, a0: f32, a1: f32, a2: f32) {
        self.b0 = b0 / a0;
        self.b1 = b1 / a0;
        self.b2 = b2 / a0;
        self.a1 = a1 / a0;
        self.a2 = a2 / a0;
    }

    #[inline]
    fn process(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

/// 3-Band Parametric EQ (Low Shelf 120Hz / Mid Peak 2.5kHz / High Shelf 8kHz).
#[derive(Debug, Clone)]
pub struct ThreeBandEq {
    sample_rate: f32,
    low: Biquad,
    mid: Biquad,
    high: Biquad,
    gains_db: (f32, f32, f32),
}

impl ThreeBandEq {
    pub fn new(sample_rate: f32) -> Self {
        Self {
            sample_rate: sample_rate.max(8000.0),
            low: Biquad::bypass(),
            mid: Biquad::bypass(),
            high: Biquad::bypass(),
            gains_db: (0.0, 0.0, 0.0),
        }
    }

    pub fn set_gains_db(&mut self, low_db: f32, mid_db: f32, high_db: f32) {
        let next = (
            low_db.clamp(-12.0, 12.0),
            mid_db.clamp(-12.0, 12.0),
            high_db.clamp(-12.0, 12.0),
        );
        if (self.gains_db.0 - next.0).abs() > 0.01
            || (self.gains_db.1 - next.1).abs() > 0.01
            || (self.gains_db.2 - next.2).abs() > 0.01
        {
            self.gains_db = next;
            self.low.set_low_shelf(self.sample_rate, 120.0, next.0);
            self.mid.set_peaking(self.sample_rate, 2500.0, 1.0, next.1);
            self.high.set_high_shelf(self.sample_rate, 8000.0, next.2);
        }
    }

    pub fn reset(&mut self) {
        self.low.reset();
        self.mid.reset();
        self.high.reset();
    }

    #[inline]
    pub fn process_sample(&mut self, x: f32) -> f32 {
        let x = self.low.process(x);
        let x = self.mid.process(x);
        self.high.process(x)
    }
}
