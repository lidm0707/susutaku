//! Token counts and wall-clock times of one generation.

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GenStats {
    pub prompt_tokens: usize,
    pub prompt_secs: f64,
    pub decode_tokens: usize,
    pub decode_secs: f64,
}

impl GenStats {
    /// Prompt tokens per second; 0 when the provider reported no timing.
    pub fn prompt_tps(&self) -> f64 {
        rate(self.prompt_tokens, self.prompt_secs)
    }

    /// Generated tokens per second; 0 when the provider reported no timing.
    pub fn decode_tps(&self) -> f64 {
        rate(self.decode_tokens, self.decode_secs)
    }
}

fn rate(tokens: usize, secs: f64) -> f64 {
    if secs > 0.0 {
        tokens as f64 / secs
    } else {
        0.0
    }
}
