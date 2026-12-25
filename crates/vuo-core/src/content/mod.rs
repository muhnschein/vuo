//! Article HTML → something Silica can draw.
//!
//! Entry point: [`transform()`](transform::transform). [`transform`](mod@transform) says why
//! tokenizer not DOM walk; [`block`] why output list is flat.

pub mod attachments;
pub mod block;
mod lettering;
pub mod transform;
pub mod url;

pub use attachments::attach;
pub use block::{
    BlockKind, Document, MediaFetch, Medium, RenderBlock, Span, SpanStyle, TableCell, Truncation,
};
pub use transform::{transform, Limits, TransformContext};
pub use url::{MediaDecision, MediaPolicy, MediaUrl, UnproxiedMedia};
