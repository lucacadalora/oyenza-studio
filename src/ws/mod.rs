#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::Socket;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
pub use mac::Socket;

/// Unit tests of the protocol run on Linux, which has no socket here.
#[cfg(not(any(windows, target_os = "macos")))]
#[derive(Clone)]
pub struct Socket;
#[cfg(not(any(windows, target_os = "macos")))]
impl Socket {
    pub fn connect(_: &str, _: u16, _: bool, _: &str, _: &str) -> Result<Socket, String> { Err("no socket on this system".into()) }
    pub fn binary(&self, _: &[u8]) -> Result<(), String> { unreachable!() }
    pub fn text(&self, _: &str) -> Result<(), String> { unreachable!() }
    pub fn receive(&self) -> Result<Option<String>, String> { unreachable!() }
    pub fn close(&self) {}
}
