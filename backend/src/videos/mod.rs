//! What happens to a video after its upload: processing and deletion.
//!
//! Nothing here knows about HTTP requests, so it can move to a separate worker process as it
//! is: PostgreSQL is the queue, and [`processor::VideoProcessor::run`] is the worker.

pub mod deletion;
pub mod media;
pub mod processor;
