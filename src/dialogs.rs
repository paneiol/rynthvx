//! File/message dialog shims.
//!
//! Desktop platforms use `rfd`. iOS has no `rfd` backend, so on iOS these
//! types call the native UIKit bridge in `ios/RynthV/Bridge.m`: document
//! pickers (UIDocumentPickerViewController), a file-name prompt for save
//! dialogs (files land in `Documents/Exports`, visible in the Files app) and
//! UIAlertController message dialogs.

#[cfg(not(target_os = "ios"))]
pub use rfd::{FileDialog, MessageButtons, MessageDialog, MessageDialogResult};

#[cfg(target_os = "ios")]
pub use ios::{FileDialog, MessageButtons, MessageDialog, MessageDialogResult};

#[cfg(target_os = "ios")]
mod ios {
    use std::{
        ffi::{CStr, CString, c_char, c_int},
        path::{Path, PathBuf},
    };

    const PICK_ONE_FILE: c_int = 0;
    const PICK_FILES: c_int = 1;
    const PICK_FOLDER: c_int = 2;
    const PICK_SAVE: c_int = 3;

    unsafe extern "C" {
        fn rynthvx_ios_pick_paths(
            mode: c_int,
            title: *const c_char,
            extensions: *const c_char,
            start_directory: *const c_char,
            suggested_name: *const c_char,
        ) -> *mut c_char;
        fn rynthvx_ios_free_string(value: *mut c_char);
        fn rynthvx_ios_message(
            title: *const c_char,
            description: *const c_char,
            labels: *const *const c_char,
            label_count: c_int,
        ) -> c_int;
    }

    fn c_string(value: &str) -> Option<CString> {
        CString::new(value).ok()
    }

    fn ptr(c_string: Option<&CString>) -> *const c_char {
        c_string.map_or(std::ptr::null(), |value| value.as_ptr())
    }

    fn pick_paths(
        mode: c_int,
        title: Option<&str>,
        extensions: &[String],
        start_directory: Option<&Path>,
        suggested_name: Option<&str>,
    ) -> Option<Vec<PathBuf>> {
        let title = title.and_then(c_string);
        let extensions = c_string(&extensions.join(","));
        let start_directory = start_directory
            .map(|path| path.to_string_lossy())
            .and_then(|path| c_string(&path));
        let suggested_name = suggested_name.and_then(c_string);
        // SAFETY: all pointers are either null or valid NUL-terminated strings
        // that outlive the call; the returned string is freed below.
        let raw = unsafe {
            rynthvx_ios_pick_paths(
                mode,
                ptr(title.as_ref()),
                ptr(extensions.as_ref()),
                ptr(start_directory.as_ref()),
                ptr(suggested_name.as_ref()),
            )
        };
        if raw.is_null() {
            return None;
        }
        // SAFETY: `raw` is a NUL-terminated UTF-8 string owned by us until freed.
        let joined = unsafe { CStr::from_ptr(raw) }
            .to_string_lossy()
            .into_owned();
        // SAFETY: `raw` came from `rynthvx_ios_pick_paths` (malloc'd copy).
        unsafe { rynthvx_ios_free_string(raw) };
        let paths: Vec<PathBuf> = joined
            .lines()
            .filter(|line| !line.is_empty())
            .map(PathBuf::from)
            .collect();
        (!paths.is_empty()).then_some(paths)
    }

    pub struct FileDialog {
        title: Option<String>,
        directory: Option<PathBuf>,
        file_name: Option<String>,
        extensions: Vec<String>,
    }

    impl FileDialog {
        pub fn new() -> Self {
            Self {
                title: None,
                directory: None,
                file_name: None,
                extensions: Vec::new(),
            }
        }

        pub fn set_title(mut self, title: impl Into<String>) -> Self {
            self.title = Some(title.into());
            self
        }

        pub fn set_directory(mut self, directory: impl AsRef<Path>) -> Self {
            self.directory = Some(directory.as_ref().to_path_buf());
            self
        }

        pub fn set_file_name(mut self, name: impl Into<String>) -> Self {
            self.file_name = Some(name.into());
            self
        }

        pub fn add_filter(mut self, _name: impl Into<String>, extensions: &[&str]) -> Self {
            for extension in extensions {
                let extension = extension.trim_start_matches('.').to_ascii_lowercase();
                if !extension.is_empty() && !self.extensions.contains(&extension) {
                    self.extensions.push(extension);
                }
            }
            self
        }

        pub fn pick_file(self) -> Option<PathBuf> {
            pick_paths(
                PICK_ONE_FILE,
                self.title.as_deref(),
                &self.extensions,
                self.directory.as_deref(),
                self.file_name.as_deref(),
            )
            .and_then(|mut paths| paths.drain(..).next())
        }

        pub fn pick_files(self) -> Option<Vec<PathBuf>> {
            pick_paths(
                PICK_FILES,
                self.title.as_deref(),
                &self.extensions,
                self.directory.as_deref(),
                self.file_name.as_deref(),
            )
        }

        pub fn pick_folder(self) -> Option<PathBuf> {
            pick_paths(
                PICK_FOLDER,
                self.title.as_deref(),
                &[],
                self.directory.as_deref(),
                self.file_name.as_deref(),
            )
            .and_then(|mut paths| paths.drain(..).next())
        }

        pub fn save_file(self) -> Option<PathBuf> {
            pick_paths(
                PICK_SAVE,
                self.title.as_deref(),
                &self.extensions,
                self.directory.as_deref(),
                self.file_name.as_deref(),
            )
            .and_then(|mut paths| paths.drain(..).next())
        }
    }

    impl Default for FileDialog {
        fn default() -> Self {
            Self::new()
        }
    }

    pub struct MessageDialog {
        title: Option<String>,
        description: Option<String>,
        buttons: MessageButtons,
    }

    impl MessageDialog {
        pub fn new() -> Self {
            Self {
                title: None,
                description: None,
                buttons: MessageButtons::Ok,
            }
        }

        pub fn set_title(mut self, title: impl Into<String>) -> Self {
            self.title = Some(title.into());
            self
        }

        pub fn set_description(mut self, description: impl Into<String>) -> Self {
            self.description = Some(description.into());
            self
        }

        pub fn set_buttons(mut self, buttons: MessageButtons) -> Self {
            self.buttons = buttons;
            self
        }

        pub fn show(self) -> MessageDialogResult {
            let buttons = self.buttons;
            let labels: Vec<&str> = match buttons {
                MessageButtons::Ok => vec!["OK"],
                MessageButtons::OkCancel => vec!["OK", "Cancel"],
                MessageButtons::YesNo => vec!["Yes", "No"],
                MessageButtons::YesNoCancel => vec!["Yes", "No", "Cancel"],
            };
            let labels: Vec<CString> = labels
                .iter()
                .filter_map(|label| c_string(label))
                .collect();
            let pointers: Vec<*const c_char> = labels.iter().map(|label| label.as_ptr()).collect();
            let title = self.title.as_deref().and_then(c_string);
            let description = self.description.as_deref().and_then(c_string);
            // SAFETY: the label pointers stay valid for the duration of the
            // call; the function only reads them.
            let chosen = unsafe {
                rynthvx_ios_message(
                    ptr(title.as_ref()),
                    ptr(description.as_ref()),
                    pointers.as_ptr(),
                    pointers.len() as c_int,
                )
            };
            let default = MessageDialogResult::Cancel;
            let results: Vec<MessageDialogResult> = match buttons {
                MessageButtons::Ok => vec![MessageDialogResult::Ok],
                MessageButtons::OkCancel => vec![
                    MessageDialogResult::Ok,
                    MessageDialogResult::Cancel,
                ],
                MessageButtons::YesNo => vec![
                    MessageDialogResult::Yes,
                    MessageDialogResult::No,
                ],
                MessageButtons::YesNoCancel => vec![
                    MessageDialogResult::Yes,
                    MessageDialogResult::No,
                    MessageDialogResult::Cancel,
                ],
            };
            usize::try_from(chosen)
                .ok()
                .and_then(|index| results.get(index).cloned())
                .unwrap_or(default)
        }
    }

    impl Default for MessageDialog {
        fn default() -> Self {
            Self::new()
        }
    }

    #[derive(Clone, Copy, Debug, Default)]
    pub enum MessageButtons {
        #[default]
        Ok,
        OkCancel,
        YesNo,
        YesNoCancel,
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum MessageDialogResult {
        Yes,
        No,
        Cancel,
        Ok,
        Custom(String),
    }
}
