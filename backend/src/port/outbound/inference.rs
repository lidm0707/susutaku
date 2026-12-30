//! Inference port.

use crate::domain::ReplyRx;

/// Port: queues one generation on the model; the result arrives on the
/// returned receiver.
pub trait Inference: Send + Sync + 'static {
    fn submit(&self, prompt: String, max_tokens: usize, think: bool) -> Result<ReplyRx, String>;

    /// Tokens a reply to a turn that asked for `asked` really stops at. An
    /// engine with a limit of its own says so here, so a cut reply is seen.
    fn reply_limit(&self, asked: usize) -> usize {
        asked
    }

    /// Same as [`Self::submit`] with an optional attached image (data URL).
    /// Engines that cannot see images ignore it (default); vision-capable
    /// engines send it as a multimodal content part.
    fn submit_with_image(
        &self,
        prompt: String,
        image: Option<String>,
        max_tokens: usize,
        think: bool,
    ) -> Result<ReplyRx, String> {
        let _ = image;
        self.submit(prompt, max_tokens, think)
    }
}
