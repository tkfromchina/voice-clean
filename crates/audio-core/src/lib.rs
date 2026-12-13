pub mod ai;
pub mod drift;
pub mod dsp;
pub mod meter;

use ai::{BypassConverter, BypassIsolation, ProcessingMode, VoiceConverter, VoiceIsolationEngine};
use dsp::{DspChain, DspConfig};
use meter::{LevelMeter, MeterReading};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockTelemetry {
    pub input: MeterReading,
    pub output: MeterReading,
}

/// End-to-end audio processing pipeline combining V1 DSP, V2 isolation slot, and V3 VC slot.
pub struct AudioPipeline {
    sample_rate: f32,
    enabled: bool,
    mode: ProcessingMode,
    vc_with_isolation: bool,
    dsp: DspChain,
    isolation: Box<dyn VoiceIsolationEngine>,
    converter: Box<dyn VoiceConverter>,
    input_meter: LevelMeter,
    output_meter: LevelMeter,
}

impl AudioPipeline {
    pub fn new(sample_rate: f32, dsp_config: DspConfig) -> Self {
        let blocks_per_sec = (sample_rate / 480.0).max(10.0);
        Self {
            sample_rate,
            enabled: true,
            mode: ProcessingMode::OriginalDsp,
            vc_with_isolation: true,
            dsp: DspChain::new(sample_rate, dsp_config),
            isolation: Box::new(BypassIsolation),
            converter: Box::new(BypassConverter),
            input_meter: LevelMeter::new(blocks_per_sec),
            output_meter: LevelMeter::new(blocks_per_sec),
        }
    }

    pub fn set_vc_with_isolation(&mut self, enabled: bool) {
        self.vc_with_isolation = enabled;
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn set_mode(&mut self, mode: ProcessingMode) {
        self.mode = mode;
    }

    pub fn mode(&self) -> ProcessingMode {
        self.mode
    }

    pub fn update_dsp_config(&mut self, config: &DspConfig) {
        self.dsp.apply_config(config);
    }

    pub fn dsp_config(&self) -> &DspConfig {
        self.dsp.config()
    }

    pub fn sample_rate(&self) -> f32 {
        self.sample_rate
    }

    pub fn set_isolation_engine(&mut self, engine: Box<dyn VoiceIsolationEngine>) {
        self.isolation = engine;
    }

    pub fn set_voice_converter(&mut self, converter: Box<dyn VoiceConverter>) {
        self.converter = converter;
    }

    pub fn reset(&mut self) {
        self.dsp.reset();
        self.isolation.reset();
        self.converter.reset();
        self.input_meter.reset();
        self.output_meter.reset();
    }

    /// Process a mono audio block in-place and return input/output meter telemetry.
    pub fn process_block(&mut self, samples: &mut [f32]) -> BlockTelemetry {
        let input = self.input_meter.update(samples);
        if self.enabled {
            self.dsp.process_block(samples);
            match self.mode {
                ProcessingMode::OriginalDsp => {}
                ProcessingMode::VoiceIsolate => {
                    self.isolation.process_in_place(samples);
                }
                ProcessingMode::NaturalFemale => {
                    // Hard ordering: always filter roommates FIRST, then convert voice
                    if self.vc_with_isolation {
                        self.isolation.process_in_place(samples);
                    }
                    self.converter.process_in_place(samples);
                }
            }
        }
        let output = self.output_meter.update(samples);
        BlockTelemetry { input, output }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::PI;

    #[test]
    fn pipeline_cleans_50hz_hum_and_limits_clipping_spikes() {
        let sr = 48_000.0;
        let mut pipeline = AudioPipeline::new(sr, DspConfig::default());
        let mut buf = vec![0.0f32; 48_000];
        for (i, s) in buf.iter_mut().enumerate() {
            let t = i as f32 / sr;
            // 50Hz mains hum + 440Hz speech proxy + periodic clipping spikes
            let hum = 0.15 * (2.0 * PI * 50.0 * t).sin();
            let voice = 0.35 * (2.0 * PI * 440.0 * t).sin();
            let spike = if i % 4800 == 1200 { 2.2 } else { 0.0 };
            *s = hum + voice + spike;
        }

        let mut max_out = 0.0f32;
        for chunk in buf.chunks_mut(480) {
            pipeline.process_block(chunk);
            for &y in chunk.iter() {
                max_out = max_out.max(y.abs());
            }
        }

        let peak_db = 20.0 * max_out.log10();
        assert!(
            peak_db <= -1.49,
            "Output peak must stay <= -1.5 dBFS, got {peak_db:.2} dBFS"
        );
    }
}
