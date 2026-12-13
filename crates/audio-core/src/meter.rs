use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeterReading {
    pub rms_db: f32,
    pub peak_db: f32,
}

/// Real-time smoothed RMS & Peak level meter (-60 dBFS floor to 0 dBFS).
#[derive(Debug, Clone)]
pub struct LevelMeter {
    rms_smooth: f32,
    peak_smooth: f32,
    release_coeff: f32,
}

impl LevelMeter {
    pub const FLOOR_DB: f32 = -60.0;

    pub fn new(blocks_per_sec: f32) -> Self {
        let rate = blocks_per_sec.max(10.0);
        Self {
            rms_smooth: 0.0,
            peak_smooth: 0.0,
            release_coeff: (-1.0 / (rate * 0.18)).exp(),
        }
    }

    pub fn update(&mut self, samples: &[f32]) -> MeterReading {
        if samples.is_empty() {
            return self.current();
        }
        let mut sum_sq = 0.0f32;
        let mut peak = 0.0f32;
        for &s in samples {
            let a = s.abs();
            sum_sq += s * s;
            if a > peak {
                peak = a;
            }
        }
        let rms = (sum_sq / samples.len() as f32).sqrt();

        self.rms_smooth = if rms > self.rms_smooth {
            rms
        } else {
            self.release_coeff * self.rms_smooth + (1.0 - self.release_coeff) * rms
        };
        self.peak_smooth = if peak > self.peak_smooth {
            peak
        } else {
            self.release_coeff * self.peak_smooth + (1.0 - self.release_coeff) * peak
        };

        self.current()
    }

    pub fn current(&self) -> MeterReading {
        MeterReading {
            rms_db: lin_to_db(self.rms_smooth),
            peak_db: lin_to_db(self.peak_smooth),
        }
    }

    pub fn reset(&mut self) {
        self.rms_smooth = 0.0;
        self.peak_smooth = 0.0;
    }
}

#[inline]
pub fn lin_to_db(x: f32) -> f32 {
    if x <= 1e-6 {
        LevelMeter::FLOOR_DB
    } else {
        (20.0 * x.log10()).max(LevelMeter::FLOOR_DB)
    }
}
