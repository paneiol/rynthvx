//! System clipboard shim for the script `clipboard.get`/`clipboard.set` requests.
//!
//! Desktop platforms use `arboard`. `arboard` has no iOS backend, so on iOS
//! these types call the UIPasteboard bridge in `ios/RynthV/Bridge.m`.

#[cfg(not(target_os = "ios"))]
pub use arboard::Clipboard;

#[cfg(target_os = "ios")]
mod ios {
    use std::ffi::{CStr, CString, c_char};

    unsafe extern "C" {
        fn rynthvx_ios_clipboard_get() -> *mut c_char;
        fn rynthvx_ios_clipboard_set(text: *const c_char);
        fn rynthvx_ios_free_string(value: *mut c_char);
    }

    pub struct Clipboard;

    impl Clipboard {
        pub fn new() -> Result<Self, String> {
            Ok(Self)
        }

        pub fn get_text(&mut self) -> Result<String, String> {
            // SAFETY: the bridge returns either null or a NUL-terminated UTF-8
            // string that we free after copying it.
            let raw = unsafe { rynthvx_ios_clipboard_get() };
            if raw.is_null() {
                return Ok(String::new());
            }
            let text = unsafe { CStr::from_ptr(raw) }
                .to_string_lossy()
                .into_owned();
            unsafe { rynthvx_ios_free_string(raw) };
            Ok(text)
        }

        pub fn set_text(&mut self, text: impl Into<String>) -> Result<(), String> {
            let text = CString::new(text.into()).map_err(|error| error.to_string())?;
            // SAFETY: `text` is a valid NUL-terminated string for the call.
            unsafe { rynthvx_ios_clipboard_set(text.as_ptr()) };
            Ok(())
        }
    }
}

#[cfg(target_os = "ios")]
pub use ios::Clipboard;
