use rtrb::{Consumer, Producer, RingBuffer};

/// Lock-free cross-clock-domain drift compensator.
/// Bridges physical capture clock (e.g., USB-C mic) and virtual playback clock (e.g., VB-CABLE)
/// using an SPSC ring buffer and a PI-controlled fractional resampler to prevent multi-hour xruns.
pub struct DriftProducer {
    producer: Producer<f32>,
    dropped_samples: u64,
}

impl DriftProducer {
    /// Push mono 48kHz samples from the capture callback without allocating or locking.
    pub fn push_slice(&mut self, samples: &[f32]) -> usize {
        let mut written = 0usize;
        for &s in samples {
            if self.producer.push(s).is_ok() {
                written += 1;
            } else {
                self.dropped_samples += 1;
            }
        }
        written
    }

    pub fn dropped_samples(&self) -> u64 {
        self.dropped_samples
    }
}

pub struct DriftConsumer {
    consumer: Consumer<f32>,
    target_fill: f64,
    kp: f64,
    ki: f64,
    integral: f64,
    ratio: f64,
    frac_pos: f64,
    prev_sample: f32,
    curr_sample: f32,
    primed: bool,
    underruns: u64,
}

impl DriftConsumer {
    /// Fill `out` from the lock-free ring buffer while smoothly tracking clock drift.
    pub fn pull_slice(&mut self, out: &mut [f32]) {
        let available = self.consumer.slots() as f64;

        // Wait until buffer reaches half target fill on initial startup to avoid immediate underrun
        if !self.primed {
            if available < self.target_fill * 0.5 {
                out.fill(0.0);
                return;
            }
            self.prev_sample = self.consumer.pop().unwrap_or(0.0);
            self.curr_sample = self.consumer.pop().unwrap_or(self.prev_sample);
            self.primed = true;
        }

        // PI controller adjusts consumption rate within +/-0.5% to lock fill level at target_fill
        let error = available - self.target_fill;
        self.integral = (self.integral + error).clamp(-48_000.0, 48_000.0);
        let control = self.kp * error + self.ki * self.integral;
        self.ratio = (1.0 + control).clamp(0.995, 1.005);

        for slot in out.iter_mut() {
            while self.frac_pos >= 1.0 {
                self.frac_pos -= 1.0;
                self.prev_sample = self.curr_sample;
                match self.consumer.pop() {
                    Ok(next) => self.curr_sample = next,
                    Err(_) => {
                        self.underruns += 1;
                        self.curr_sample = 0.0;
                        break;
                    }
                }
            }
            let t = self.frac_pos as f32;
            *slot = self.prev_sample + (self.curr_sample - self.prev_sample) * t;
            self.frac_pos += self.ratio;
        }
    }

    pub fn current_ratio(&self) -> f64 {
        self.ratio
    }

    pub fn underruns(&self) -> u64 {
        self.underruns
    }
}

/// Create a matched lock-free `(DriftProducer, DriftConsumer)` pair.
/// `capacity_samples` should typically be ~4x `target_fill_samples` (e.g., 4096 cap / 960 target @ 48kHz = 20ms).
pub fn create_drift_channel(
    capacity_samples: usize,
    target_fill_samples: usize,
) -> (DriftProducer, DriftConsumer) {
    let cap = capacity_samples.max(256);
    let target = target_fill_samples.clamp(64, cap / 2) as f64;
    let (producer, consumer) = RingBuffer::new(cap);
    (
        DriftProducer {
            producer,
            dropped_samples: 0,
        },
        DriftConsumer {
            consumer,
            target_fill: target,
            kp: 1.5e-6,
            ki: 1.0e-9,
            integral: 0.0,
            ratio: 1.0,
            frac_pos: 0.0,
            prev_sample: 0.0,
            curr_sample: 0.0,
            primed: false,
            underruns: 0,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_clock_drift_without_underrun_or_overflow() {
        let (mut tx, mut rx) = create_drift_channel(4096, 960);
        // Pre-fill to steady-state target latency (960 samples = 20ms @ 48kHz)
        let prime = [0.25f32; 960];
        tx.push_slice(&prime);

        // Simulate producer running slightly faster (+0.2% clock drift)
        let mut out = [0.0f32; 480];
        let fast_in = [0.25f32; 481];
        for _ in 0..300 {
            tx.push_slice(&fast_in);
            rx.pull_slice(&mut out);
        }
        assert_eq!(tx.dropped_samples(), 0);
        assert_eq!(rx.underruns(), 0);
        assert!(
            rx.current_ratio() > 1.0,
            "Ratio should speed up to absorb faster producer, got {}",
            rx.current_ratio()
        );
    }
}
