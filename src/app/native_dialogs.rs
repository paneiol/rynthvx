//! Asynchronous native file and message dialogs.
//!
//! On iOS the egui frame runs inside `drawRect:`. Opening a
//! `UIDocumentPickerViewController` synchronously there and pumping a nested
//! run loop deadlocks the presentation: CoreAnimation cannot finish the frame
//! that is blocked waiting for the picker, so UIKit never completes the
//! transition and never calls the delegate. The only way out is to return from
//! the frame first.
//!
//! The bridge therefore runs on a worker thread: it dispatches the
//! presentation to the main queue, presents immediately (no nested run loop),
//! and the worker waits on a dispatch semaphore until the delegate or alert
//! action signals it. Results are queued here and the continuation runs with
//! `&mut App` on the next update. Desktop dialogs still open synchronously,
//! but their continuations are also deferred to the next update so both
//! platforms share one code path.
//!
//! The pending registry is global rather than part of `App`, so dialogs can be
//! started from UI code that only has a `&mut Ui` and a borrowed view of the
//! app state (voice lab drafts, context-import dialog, modify dialogs).

use super::App;
use crate::dialogs::{DialogSpec, MessageButtons, MessageDialogResult, PickMode};
use eframe::egui::Context;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

pub(crate) type Paths = Option<Vec<PathBuf>>;

enum Outcome {
    Paths(Paths),
    Message(MessageDialogResult),
}

enum Pending {
    Paths(Box<dyn FnOnce(&mut App, Paths) + Send>),
    Message(Box<dyn FnOnce(&mut App, MessageDialogResult) + Send>),
}

#[derive(Default)]
struct NativeDialogs {
    next_id: u64,
    pending: BTreeMap<u64, Pending>,
    results: Vec<(u64, Outcome)>,
}

static DIALOGS: OnceLock<Mutex<NativeDialogs>> = OnceLock::new();

fn registry() -> &'static Mutex<NativeDialogs> {
    DIALOGS.get_or_init(|| Mutex::new(NativeDialogs::default()))
}

/// Opens a native file dialog; `continuation` receives the picked paths
/// (`None` when cancelled) and `&mut App` on a later update.
pub(crate) fn pick_async(
    ctx: &Context,
    spec: DialogSpec,
    mode: PickMode,
    continuation: impl FnOnce(&mut App, Paths) + Send + 'static,
) {
    #[cfg(target_os = "ios")]
    {
        let id = start(Pending::Paths(Box::new(continuation)));
        spawn(id, ctx, move || crate::dialogs::pick(&spec, mode), Outcome::Paths);
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = ctx;
        let id = start(Pending::Paths(Box::new(continuation)));
        let paths = crate::dialogs::pick(&spec, mode);
        finish(id, Outcome::Paths(paths));
    }
}

/// Shows a native alert; `continuation` receives the chosen button and
/// `&mut App` on a later update.
pub(crate) fn message_async(
    ctx: &Context,
    title: Option<String>,
    description: Option<String>,
    buttons: MessageButtons,
    continuation: impl FnOnce(&mut App, MessageDialogResult) + Send + 'static,
) {
    #[cfg(target_os = "ios")]
    {
        let id = start(Pending::Message(Box::new(continuation)));
        spawn(
            id,
            ctx,
            move || crate::dialogs::message(title.as_deref(), description.as_deref(), buttons),
            Outcome::Message,
        );
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = ctx;
        let id = start(Pending::Message(Box::new(continuation)));
        let result = crate::dialogs::message(title.as_deref(), description.as_deref(), buttons);
        finish(id, Outcome::Message(result));
    }
}

fn start(continuation: Pending) -> u64 {
    let mut dialogs = registry().lock().expect("native dialog registry");
    dialogs.next_id += 1;
    let id = dialogs.next_id;
    dialogs.pending.insert(id, continuation);
    id
}

fn finish(id: u64, outcome: Outcome) {
    let mut dialogs = registry().lock().expect("native dialog registry");
    dialogs.results.push((id, outcome));
}

#[cfg(target_os = "ios")]
fn spawn<T: Send + 'static>(
    id: u64,
    ctx: &Context,
    dialog: impl FnOnce() -> T + Send + 'static,
    wrap: impl FnOnce(T) -> Outcome + Send + 'static,
) {
    let wake = ctx.clone();
    if std::thread::Builder::new()
        .name("native-dialog".into())
        .spawn(move || {
            let result = dialog();
            finish(id, wrap(result));
            wake.request_repaint();
        })
        .is_err()
    {
        registry()
            .lock()
            .expect("native dialog registry")
            .pending
            .remove(&id);
    }
}

impl App {
    /// See [`pick_async`]; this form is convenient when `&mut App` is at hand.
    pub(crate) fn pick_async(
        &mut self,
        spec: DialogSpec,
        mode: PickMode,
        ctx: &Context,
        continuation: impl FnOnce(&mut App, Paths) + Send + 'static,
    ) {
        pick_async(ctx, spec, mode, continuation);
    }

    /// See [`message_async`].
    pub(crate) fn message_async(
        &mut self,
        title: Option<String>,
        description: Option<String>,
        buttons: MessageButtons,
        ctx: &Context,
        continuation: impl FnOnce(&mut App, MessageDialogResult) + Send + 'static,
    ) {
        message_async(ctx, title, description, buttons, continuation);
    }

    pub(super) fn poll_native_dialogs(&mut self) {
        let finished: Vec<(u64, Outcome)> = {
            let mut dialogs = registry().lock().expect("native dialog registry");
            std::mem::take(&mut dialogs.results)
        };
        for (id, outcome) in finished {
            let pending = registry()
                .lock()
                .expect("native dialog registry")
                .pending
                .remove(&id);
            match (pending, outcome) {
                (Some(Pending::Paths(continuation)), Outcome::Paths(paths)) => {
                    continuation(self, paths)
                }
                (Some(Pending::Message(continuation)), Outcome::Message(result)) => {
                    continuation(self, result)
                }
                _ => {}
            }
        }
    }
}
