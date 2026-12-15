//! System clipboard shim for the script `clipboard.get`/`clipboard.set` requests.
//!
//! Desktop platforms use `arboard`. `arboard` has no iOS backend, so on iOS
//! these stubs return an error until a `UIPasteboard` implementation is added.

#[cfg(not(target_os = "ios"))]
pub use arboard::Clipboard;

#[cfg(target_os = "ios")]
pub struct Clipboard;

#[cfg(target_os = "ios")]
impl Clipboard {
    pub fn new() -> Result<Self, String> {
        Err("System clipboard is not available on iOS yet".into())
    }

    pub fn get_text(&mut self) -> Result<String, String> {
        Err("System clipboard is not available on iOS yet".into())
    }

    pub fn set_text(&mut self, _text: impl Into<String>) -> Result<(), String> {
        Err("System clipboard is not available on iOS yet".into())
    }
}
