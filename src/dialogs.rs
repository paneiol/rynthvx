//! File/message dialog shims.
//!
//! Desktop platforms use `rfd`. iOS has no `rfd` backend (its build
//! script panics there), so on iOS these stubs simply report
//! "cancelled" until a `UIDocumentPicker`-based implementation lands.

#[cfg(not(target_os = "ios"))]
pub use rfd::{FileDialog, MessageButtons, MessageDialog, MessageDialogResult};

#[cfg(target_os = "ios")]
pub use stub::{FileDialog, MessageButtons, MessageDialog, MessageDialogResult};

#[cfg(target_os = "ios")]
mod stub {
    use std::path::{Path, PathBuf};

    pub struct FileDialog;

    impl FileDialog {
        pub fn new() -> Self {
            Self
        }

        pub fn set_title(self, _title: impl Into<String>) -> Self {
            self
        }

        pub fn set_directory(self, _directory: impl AsRef<Path>) -> Self {
            self
        }

        pub fn set_file_name(self, _name: impl Into<String>) -> Self {
            self
        }

        pub fn add_filter(self, _name: impl Into<String>, _extensions: &[&str]) -> Self {
            self
        }

        pub fn pick_file(self) -> Option<PathBuf> {
            None
        }

        pub fn pick_files(self) -> Option<Vec<PathBuf>> {
            None
        }

        pub fn pick_folder(self) -> Option<PathBuf> {
            None
        }

        pub fn save_file(self) -> Option<PathBuf> {
            None
        }
    }

    impl Default for FileDialog {
        fn default() -> Self {
            Self::new()
        }
    }

    pub struct MessageDialog;

    impl MessageDialog {
        pub fn new() -> Self {
            Self
        }

        pub fn set_title(self, _title: impl Into<String>) -> Self {
            self
        }

        pub fn set_description(self, _description: impl Into<String>) -> Self {
            self
        }

        pub fn set_buttons(self, _buttons: MessageButtons) -> Self {
            self
        }

        pub fn show(self) -> MessageDialogResult {
            MessageDialogResult::Cancel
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
