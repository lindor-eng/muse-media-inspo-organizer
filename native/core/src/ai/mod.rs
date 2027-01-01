//! What the local AI does: describing pictures, and finding them by what's in them. Everything
//! here is optional, and quietly does nothing when Ollama isn't there.

mod captions;
pub mod embeddings;
pub mod engine;
pub mod fetch;
pub mod ollama;
pub mod prompt_color;
pub mod search;
pub mod tagging;
