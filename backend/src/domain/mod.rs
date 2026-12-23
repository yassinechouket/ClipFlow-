//! Types that mean the same thing in every layer.

mod user;
mod video;

pub use user::{Email, User};
pub use video::{Video, VideoFormat, VideoStatus, original_key, thumbnail_key};
