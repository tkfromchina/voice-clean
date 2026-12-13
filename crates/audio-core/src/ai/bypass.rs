use super::{VoiceConverter, VoiceIsolationEngine};

/// Zero-overhead V1 passthrough for V2 AI Voice Isolation slot.
#[derive(Debug, Default)]
pub struct BypassIsolation;

impl VoiceIsolationEngine for BypassIsolation {
    fn name(&self) -> &'static str {
        "bypass-isolation (V1)"
    }

    fn is_ready(&self) -> bool {
        true
    }

    #[inline]
    fn process_in_place(&mut self, _samples_48k: &mut [f32]) {}

    fn reset(&mut self) {}
}

/// Zero-overhead V1/V2 passthrough for V3 Voice Conversion slot.
#[derive(Debug, Default)]
pub struct BypassConverter;

impl VoiceConverter for BypassConverter {
    fn name(&self) -> &'static str {
        "bypass-converter (V1/V2)"
    }

    fn is_ready(&self) -> bool {
        true
    }

    #[inline]
    fn process_in_place(&mut self, _samples_48k: &mut [f32]) {}

    fn reset(&mut self) {}
}
