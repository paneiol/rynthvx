//! Asynchronous native file dialogs.
//!
//! On iOS the egui frame runs inside `drawRect:`. Opening a
//! `UIDocumentPickerViewController` synchronously there and pumping a nested
//! run loop deadlocks the presentation: CoreAnimation cannot finish the frame
//! that is blocked waiting for the picker, so UIKit never completes the
//! transition and never calls the delegate. The only way out is to return from
//! the frame first.
//!
//! `App::pick_async` therefore runs the existing synchronous bridge on a
//! worker thread. The bridge forwards to the main queue, where the main run
//! loop is idle and free to present, animate and deliver delegate callbacks.
//! The picked paths come back through a channel and the continuation runs with
//! `&mut App` on the next update. Desktop dialogs stay synchronous and simply
//! invoke the continuation immediately.

use super::App;
use crate::dialogs::{DialogSpec, PickMode};
use eframe::egui::Context;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};

type Paths = Option<Vec<PathBuf>>;
type Continuation = Box<dyn FnOnce(&mut App, Paths) + Send>;

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
#[derive(Default)]
pub(crate) struct NativeDialogs {
    next_id: u64,
    sender: Option<Sender<(u64, Paths)>>,
    receiver: Option<Receiver<(u64, Paths)>>,
    pending: BTreeMap<u64, Continuation>,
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
            let dialogs = &mut self.native_dialogs;
            if dialogs.receiver.is_none() {
                let (sender, receiver) = std::sync::mpsc::channel();
                dialogs.sender = Some(sender);
                dialogs.receiver = Some(receiver);
            }
            dialogs.next_id += 1;
            let id = dialogs.next_id;
            let sender = dialogs.sender.clone().expect("channel created above");
            dialogs.pending.insert(id, Box::new(continuation));
            let wake = ctx.clone();
            if let Err(error) = std::thread::Builder::new()
                .name("native-file-dialog".into())
                .spawn(move || {
                    let paths = crate::dialogs::pick(&spec, mode);
                    let _ = sender.send((id, paths));
                    wake.request_repaint();
                })
            {
                self.native_dialogs.pending.remove(&id);
                self.error = Some(format!("Cannot open the file dialog: {error}"));
            }
        }
    }

    pub(super) fn poll_native_dialogs(&mut self) {
        #[cfg(target_os = "ios")]
        {
            let Some(receiver) = &self.native_dialogs.receiver else {
                return;
            };
            let finished: Vec<(u64, Paths)> = receiver.try_iter().collect();
            for (id, paths) in finished {
                if let Some(continuation) = self.native_dialogs.pending.remove(&id) {
                    continuation(self, paths);
                }
            }
        }
    }
}
