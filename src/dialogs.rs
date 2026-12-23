//! File/message dialog shims.
//!
//! Desktop platforms use `rfd`. iOS has no `rfd` backend, so on iOS these
//! types call the native UIKit bridge in `ios/RynthV/Bridge.m`: document
//! pickers (UIDocumentPickerViewController), a file-name prompt for save
//! dialogs (files land in `Documents/Exports`, visible in the Files app) and
//! UIAlertController message dialogs.
//!
//! [`DialogSpec`] + [`pick`] are the thread-safe form used by the app's
//! asynchronous picker (`App::pick_async`). On iOS a picker cannot be opened
//! synchronously from the UI thread: the egui frame runs inside `drawRect:`,
//! so blocking it stops CoreAnimation from ever finishing the presentation.
//! The app therefore calls [`pick`] on a worker thread, and the bridge
//! presents and waits on the main queue while the main run loop is free.

use std::path::{Path, PathBuf};

#[cfg(not(target_os = "ios"))]
pub use rfd::{FileDialog, MessageButtons, MessageDialog, MessageDialogResult};

/// Everything needed to open a file dialog, in an owned, `Send` form.
#[derive(Clone, Debug, Default)]
pub struct DialogSpec {
    pub title: Option<String>,
    pub directory: Option<PathBuf>,
    pub file_name: Option<String>,
    pub extensions: Vec<String>,
}

impl DialogSpec {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn directory(mut self, directory: impl AsRef<Path>) -> Self {
        self.directory = Some(directory.as_ref().to_path_buf());
        self
    }

    pub fn file_name(mut self, name: impl Into<String>) -> Self {
        self.file_name = Some(name.into());
        self
    }

    pub fn filter(mut self, extensions: &[&str]) -> Self {
        for extension in extensions {
            let extension = extension.trim_start_matches('.').to_ascii_lowercase();
            if !extension.is_empty() && !self.extensions.contains(&extension) {
                self.extensions.push(extension);
            }
        }
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickMode {
    File,
    Files,
    Folder,
    Save,
}

/// Opens a dialog synchronously on the calling thread.
///
/// Desktop: any thread. iOS: only a worker thread, where the bridge can
/// forward to the main queue and wait there while the main run loop is free.
pub fn pick(spec: &DialogSpec, mode: PickMode) -> Option<Vec<PathBuf>> {
    platform::pick(spec, mode)
}

#[cfg(not(target_os = "ios"))]
mod platform {
    use super::{DialogSpec, PickMode};
    use std::path::PathBuf;

    pub fn pick(spec: &DialogSpec, mode: PickMode) -> Option<Vec<PathBuf>> {
        let mut dialog = rfd::FileDialog::new();
        if let Some(title) = &spec.title {
            dialog = dialog.set_title(title);
        }
        if let Some(directory) = &spec.directory {
            dialog = dialog.set_directory(directory);
        }
        if let Some(name) = &spec.file_name {
            dialog = dialog.set_file_name(name);
        }
        if !spec.extensions.is_empty() {
            let extensions: Vec<&str> = spec.extensions.iter().map(String::as_str).collect();
            dialog = dialog.add_filter("Files", &extensions);
        }
        match mode {
            PickMode::File => dialog.pick_file().map(|path| vec![path]),
            PickMode::Files => dialog.pick_files(),
            PickMode::Folder => dialog.pick_folder().map(|path| vec![path]),
            PickMode::Save => dialog.save_file().map(|path| vec![path]),
        }
    }
}

#[cfg(target_os = "ios")]
mod platform {
    use super::{DialogSpec, PickMode};
    use std::path::PathBuf;

    pub fn pick(spec: &DialogSpec, mode: PickMode) -> Option<Vec<PathBuf>> {
        let mode = match mode {
            PickMode::File => super::ios::PICK_ONE_FILE,
            PickMode::Files => super::ios::PICK_FILES,
            PickMode::Folder => super::ios::PICK_FOLDER,
            PickMode::Save => super::ios::PICK_SAVE,
        };
        super::ios::pick_paths(
            mode,
            spec.title.as_deref(),
            &spec.extensions,
            spec.directory.as_deref(),
            spec.file_name.as_deref(),
        )
    }
}

/// Shows a message dialog with the requested buttons.
///
/// Desktop: any thread. iOS: only a worker thread (the bridge presents the
/// alert on the main queue and the worker waits on a semaphore).
pub fn message(
    title: Option<&str>,
    description: Option<&str>,
    buttons: MessageButtons,
) -> MessageDialogResult {
    let mut dialog = MessageDialog::new().set_buttons(buttons);
    if let Some(title) = title {
        dialog = dialog.set_title(title);
    }
    if let Some(description) = description {
        dialog = dialog.set_description(description);
    }
    dialog.show()
}

#[cfg(target_os = "ios")]
pub use ios::{
    FileDialog, MessageButtons, MessageDialog, MessageDialogResult, install_bridge, resolve_folder,
    restore_folder_access,
};

/// Desktop folders need no saved access.
#[cfg(not(target_os = "ios"))]
pub fn restore_folder_access() {}

/// Desktop folder paths are used as-is.
#[cfg(not(target_os = "ios"))]
pub fn resolve_folder(path: &Path) -> PathBuf {
    path.to_owned()
}

#[cfg(target_os = "ios")]
mod ios {
    use std::{
        ffi::{CStr, CString, c_char, c_int},
        path::{Path, PathBuf},
        sync::OnceLock,
    };

    /// Objective-C bridge entry points for saved folder access. Installed by
    /// the app shell at startup so tools that link the library without
    /// `Bridge.m` (such as the simulator synthesis CLI) still link cleanly
    /// and treat folder paths as plain paths.
    type FolderBridge = (
        unsafe extern "C" fn(),
        unsafe extern "C" fn(*const c_char) -> *mut c_char,
        unsafe extern "C" fn(*mut c_char),
    );
    static FOLDER_BRIDGE: OnceLock<FolderBridge> = OnceLock::new();

    /// Registers the linked Objective-C folder-access functions. Must be
    /// called once from the app shell before any voice library scan.
    pub fn install_bridge() {
        let _ = FOLDER_BRIDGE.set((
            rynthvx_ios_restore_folder_access,
            rynthvx_ios_resolved_folder_path,
            rynthvx_ios_free_string,
        ));
    }

    pub(super) const PICK_ONE_FILE: c_int = 0;
    pub(super) const PICK_FILES: c_int = 1;
    pub(super) const PICK_FOLDER: c_int = 2;
    pub(super) const PICK_SAVE: c_int = 3;

    unsafe extern "C" {
        fn rynthvx_ios_pick_paths(
            mode: c_int,
            title: *const c_char,
            extensions: *const c_char,
            start_directory: *const c_char,
            suggested_name: *const c_char,
        ) -> *mut c_char;
        fn rynthvx_ios_free_string(value: *mut c_char);
        fn rynthvx_ios_restore_folder_access();
        fn rynthvx_ios_resolved_folder_path(path: *const c_char) -> *mut c_char;
        fn rynthvx_ios_message(
            title: *const c_char,
            description: *const c_char,
            labels: *const *const c_char,
            label_count: c_int,
        ) -> c_int;
    }

    /// Re-opens access to folders the user picked outside the app (for
    /// example on an external disk) in an earlier session.
    pub fn restore_folder_access() {
        let Some((restore, _, _)) = FOLDER_BRIDGE.get() else {
            return;
        };
        // SAFETY: takes no arguments and only touches the bridge's own state.
        unsafe { restore() }
    }

    /// Maps a folder picked in an earlier session to its current path. A
    /// removable disk can come back at a different mount path; the saved
    /// bookmark knows where it is now. Returns the stored path unchanged when
    /// there is no bookmark for it.
    pub fn resolve_folder(path: &Path) -> PathBuf {
        let Some((_, resolve, free)) = FOLDER_BRIDGE.get() else {
            return path.to_owned();
        };
        let Some(key) = c_string(&path.to_string_lossy()) else {
            return path.to_owned();
        };
        // SAFETY: `key` is a valid NUL-terminated string; the returned string
        // is owned by us until freed.
        let raw = unsafe { resolve(key.as_ptr()) };
        if raw.is_null() {
            return path.to_owned();
        }
        let value = unsafe { CStr::from_ptr(raw) }.to_string_lossy().into_owned();
        // SAFETY: `raw` came from `rynthvx_ios_resolved_folder_path`.
        unsafe { free(raw) };
        PathBuf::from(value)
    }

    fn c_string(value: &str) -> Option<CString> {
        CString::new(value).ok()
    }

    fn ptr(c_string: Option<&CString>) -> *const c_char {
        c_string.map_or(std::ptr::null(), |value| value.as_ptr())
    }

    pub(super) fn pick_paths(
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
