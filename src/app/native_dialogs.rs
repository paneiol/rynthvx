//! Asynchronous native file and message dialogs.
//!
//! On iOS the egui frame runs inside `drawRect:`. Opening a
//! `UIDocumentPickerViewController` synchronously there and pumping a nested
//! run loop deadlocks the presentation: CoreAnimation cannot finish the frame
//! that is blocked waiting for the picker, so UIKit never completes the
//! transition and never calls the delegate. The only way out is to return from
//! the frame first.
//!
//! `App::pick_async` / `App::message_async` therefore run the existing
//! synchronous bridge on a worker thread. The bridge dispatches the
//! presentation to the main queue, presents immediately (no nested run loop),
//! and the worker waits on a dispatch semaphore until the delegate or alert
//! action signals it. Results come back through a channel and the continuation
//! runs with `&mut App` on the next update. Desktop dialogs stay synchronous
//! and simply invoke the continuation immediately.

use super::App;
use crate::dialogs::{DialogSpec, MessageButtons, MessageDialogResult, PickMode};
use eframe::egui::Context;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};

type Paths = Option<Vec<PathBuf>>;

enum Outcome {
    Paths(Paths),
    Message(MessageDialogResult),
}

enum Pending {
    Paths(Box<dyn FnOnce(&mut App, Paths) + Send>),
    Message(Box<dyn FnOnce(&mut App, MessageDialogResult) + Send>),
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
#[derive(Default)]
pub(crate) struct NativeDialogs {
    next_id: u64,
    sender: Option<Sender<(u64, Outcome)>>,
    receiver: Option<Receiver<(u64, Outcome)>>,
    pending: BTreeMap<u64, Pending>,
}

impl App {
    /// Opens a native file dialog and calls `continuation` with the picked
    /// paths (`None` when cancelled) without blocking the UI thread.
    pub(crate) fn pick_async(
        &mut self,
        spec: DialogSpec,
        mode: PickMode,
        ctx: &Context,
        continuation: impl FnOnce(&mut App, Paths) + Send + 'static,
    ) {
        #[cfg(not(target_os = "ios"))]
        {
            let _ = ctx;
            let paths = crate::dialogs::pick(&spec, mode);
            continuation(self, paths);
        }
        #[cfg(target_os = "ios")]
        {
            let id = self.native_dialogs.start(Pending::Paths(Box::new(continuation)));
            if let Err(error) = self.native_dialogs.spawn(id, ctx, move || crate::dialogs::pick(&spec, mode), Outcome::Paths) {
                self.error = Some(format!("Cannot open the file dialog: {error}"));
            }
        }
    }

    /// Shows a native alert and calls `continuation` with the chosen button.
    pub(crate) fn message_async(
        &mut self,
        title: Option<String>,
        description: Option<String>,
        buttons: MessageButtons,
        ctx: &Context,
        continuation: impl FnOnce(&mut App, MessageDialogResult) + Send + 'static,
    ) {
        #[cfg(not(target_os = "ios"))]
        {
            let _ = ctx;
            let result = crate::dialogs::message(title.as_deref(), description.as_deref(), buttons);
            continuation(self, result);
        }
        #[cfg(target_os = "ios")]
        {
            let id = self.native_dialogs.start(Pending::Message(Box::new(continuation)));
            if let Err(error) = self.native_dialogs.spawn(
                id,
                ctx,
                move || crate::dialogs::message(title.as_deref(), description.as_deref(), buttons),
                Outcome::Message,
            ) {
                self.error = Some(format!("Cannot open the alert: {error}"));
            }
        }
    }

    pub(super) fn poll_native_dialogs(&mut self) {
        #[cfg(target_os = "ios")]
        {
            let Some(receiver) = &self.native_dialogs.receiver else {
                return;
            };
            let finished: Vec<(u64, Outcome)> = receiver.try_iter().collect();
            for (id, outcome) in finished {
                match (self.native_dialogs.pending.remove(&id), outcome) {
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
}

#[cfg(target_os = "ios")]
impl NativeDialogs {
    fn start(&mut self, continuation: Pending) -> u64 {
        if self.receiver.is_none() {
            let (sender, receiver) = std::sync::mpsc::channel();
            self.sender = Some(sender);
            self.receiver = Some(receiver);
        }
        self.next_id += 1;
        let id = self.next_id;
        self.pending.insert(id, continuation);
        id
    }

    /// Runs `dialog` on a worker thread and reports its result on the channel.
    fn spawn<T: Send + 'static>(
        &mut self,
        id: u64,
        ctx: &Context,
        dialog: impl FnOnce() -> T + Send + 'static,
        wrap: impl FnOnce(T) -> Outcome + Send + 'static,
    ) -> std::io::Result<()> {
        let sender = self.sender.clone().expect("channel created by start");
        let wake = ctx.clone();
        let result = std::thread::Builder::new()
            .name("native-dialog".into())
            .spawn(move || {
                let result = dialog();
                let _ = sender.send((id, wrap(result)));
                wake.request_repaint();
            });
        if result.is_err() {
            self.pending.remove(&id);
        }
        result.map(|_| ())
    }
}
