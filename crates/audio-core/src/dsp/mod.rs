pub mod eq;
pub mod gate;
pub mod hpf;
pub mod limiter;

pub use eq::{EqPreset, ThreeBandEq};
pub use gate::NoiseGate;
pub use hpf::ButterworthHpf;
pub use limiter::HardLimiter;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DspConfig {
    pub hpf_enabled: bool,
    pub hpf_cutoff_hz: f32,
    pub gate_enabled: bool,
    pub gate_threshold_db: f32,
    pub eq_preset: EqPreset,
    pub eq_low_db: f32,
    pub eq_mid_db: f32,
    pub eq_high_db: f32,
    pub limiter_enabled: bool,
}

impl Default for DspConfig {
    fn default() -> Self {
        Self {
            hpf_enabled: true,
            hpf_cutoff_hz: 80.0,
            gate_enabled: true,
            gate_threshold_db: -42.0,
            eq_preset: EqPreset::Natural,
            eq_low_db: 0.0,
            eq_mid_db: 0.0,
            eq_high_db: 0.0,
            limiter_enabled: true,
        }
    }
}

/// Complete V1 48kHz DSP Chain: HPF -> Noise Gate -> 3-Band EQ -> Hard Limiter (-1.5 dBFS).
#[derive(Debug, Clone)]
pub struct DspChain {
    hpf: ButterworthHpf,
    gate: NoiseGate,
    eq: ThreeBandEq,
    limiter: HardLimiter,
    config: DspConfig,
}

impl DspChain {
    pub fn new(sample_rate: f32, config: DspConfig) -> Self {
        let mut chain = Self {
            hpf: ButterworthHpf::new(sample_rate, config.hpf_cutoff_hz),
            gate: NoiseGate::new(sample_rate, config.gate_threshold_db),
            eq: ThreeBandEq::new(sample_rate),
            limiter: HardLimiter::new(sample_rate, HardLimiter::DEFAULT_CEILING_DB),
            config: config.clone(),
        };
        chain.apply_config(&config);
        chain
    }

    pub fn apply_config(&mut self, config: &DspConfig) {
        self.config = config.clone();
        self.hpf.set_cutoff(config.hpf_cutoff_hz);
        self.gate.set_threshold_db(config.gate_threshold_db);
        let (low, mid, high) = match config.eq_preset {
            EqPreset::Custom => (config.eq_low_db, config.eq_mid_db, config.eq_high_db),
            preset => preset.gains_db(),
        };
        self.eq.set_gains_db(low, mid, high);
    }

    pub fn config(&self) -> &DspConfig {
        &self.config
    }

    pub fn reset(&mut self) {
        self.hpf.reset();
        self.gate.reset();
        self.eq.reset();
        self.limiter.reset();
    }

    #[inline]
    pub fn process_sample(&mut self, mut x: f32) -> f32 {
        if self.config.hpf_enabled {
            x = self.hpf.process_sample(x);
        }
        if self.config.gate_enabled {
            x = self.gate.process_sample(x);
        }
        x = self.eq.process_sample(x);
        if self.config.limiter_enabled {
            x = self.limiter.process_sample(x);
        }
        x
    }

    pub fn process_block(&mut self, samples: &mut [f32]) {
        for s in samples.iter_mut() {
            *s = self.process_sample(*s);
        }
    }
}
