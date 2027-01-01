use protocol::{Link, Request};
use std::{io, time::Duration};

/// Moves frames to and from the keyboard. Only a checked [`Request`] can be sent.
pub trait Transport {
    fn link(&self) -> Link;
    fn send(&mut self, request: &Request) -> io::Result<()>;
    /// Next input frame without the report ID, or `None` if nothing arrived in time.
    fn receive(&mut self, timeout: Duration) -> io::Result<Option<Vec<u8>>>;
    fn pause(&mut self, duration: Duration);
}
