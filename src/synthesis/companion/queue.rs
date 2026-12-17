//! Background batch download queue: downloads selected product revisions from
//! a companion into `Imports/`, verifies them, then installs each revision
//! atomically into the canonical library layout.
//!
//! A failed transfer keeps its `.part`/staged files so `retry` resumes from the
//! already verified progress. A cancelled job removes its staging folder.

use super::client::{SourceClient, TransferError};
use super::protocol::SourceProduct;
use crate::synthesis::install::{self, Kind};
use crate::synthesis::voice::VoiceRevision;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JobState {
    Queued,
    Running,
    Completed,
    Failed(String),
    Cancelled,
}

#[derive(Clone, Debug)]
pub struct JobView {
    pub id: u64,
    pub product_id: String,
    pub product_name: String,
    pub product_kind: Kind,
    pub revision: VoiceRevision,
    pub total_bytes: u64,
    pub done_bytes: u64,
    pub state: JobState,
}

#[derive(Clone)]
struct JobRequest {
    product: SourceProduct,
    revision: VoiceRevision,
}

struct JobSlot {
    id: u64,
    request: JobRequest,
    state: JobState,
    done_bytes: u64,
    total_bytes: u64,
    cancel: Arc<AtomicBool>,
}

struct QueueInner {
    jobs: Vec<JobSlot>,
    next_id: u64,
    shutdown: bool,
}

/// Owns the worker thread driving a `DownloadQueue`.
pub struct DownloadQueue {
    inner: Arc<Mutex<QueueInner>>,
    thread: Option<JoinHandle<()>>,
}

impl DownloadQueue {
    /// `staging_parent` is where job folders are created (on iOS this is
    /// `Documents/Imports`). When `library_override` is `None`, revisions
    /// install into RynthVX's own library folder for their kind; tests pass a
    /// temporary folder here.
    pub fn new(
        client: SourceClient,
        staging_parent: PathBuf,
        library_override: Option<PathBuf>,
    ) -> Self {
        let inner = Arc::new(Mutex::new(QueueInner {
            jobs: Vec::new(),
            next_id: 1,
            shutdown: false,
        }));
        let worker_inner = inner.clone();
        let thread = thread::spawn(move || {
            worker_loop(client, staging_parent, library_override, worker_inner);
        });
        Self {
            inner,
            thread: Some(thread),
        }
    }

    /// Queues one product revision and returns its job id.
    pub fn enqueue(&self, product: SourceProduct, revision: VoiceRevision) -> u64 {
        let total_bytes = product.revision(revision).map(|source| source.bytes).unwrap_or(0);
        let mut guard = self.inner.lock().expect("download queue lock");
        let id = guard.next_id;
        guard.next_id += 1;
        guard.jobs.push(JobSlot {
            id,
            request: JobRequest { product, revision },
            state: JobState::Queued,
            done_bytes: 0,
            total_bytes,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        id
    }

    pub fn cancel(&self, id: u64) {
        let mut guard = self.inner.lock().expect("download queue lock");
        let Some(job) = guard.jobs.iter_mut().find(|job| job.id == id) else {
            return;
        };
        match job.state {
            JobState::Queued => {
                job.state = JobState::Cancelled;
                job.done_bytes = 0;
            }
            JobState::Running => {
                job.cancel.store(true, Ordering::Release);
            }
            _ => {}
        }
    }

    pub fn retry(&self, id: u64) {
        let mut guard = self.inner.lock().expect("download queue lock");
        if let Some(job) = guard.jobs.iter_mut().find(|job| job.id == id)
            && matches!(job.state, JobState::Failed(_) | JobState::Cancelled)
        {
            job.state = JobState::Queued;
            job.done_bytes = 0;
            job.cancel.store(false, Ordering::Release);
        }
    }

    pub fn snapshot(&self) -> Vec<JobView> {
        let guard = self.inner.lock().expect("download queue lock");
        guard
            .jobs
            .iter()
            .map(|job| JobView {
                id: job.id,
                product_id: job.request.product.id.clone(),
                product_name: job.request.product.name.clone(),
                product_kind: job.request.product.kind,
                revision: job.request.revision,
                total_bytes: job.total_bytes,
                done_bytes: job.done_bytes,
                state: job.state.clone(),
            })
            .collect()
    }

    pub fn clear_finished(&self) {
        let mut guard = self.inner.lock().expect("download queue lock");
        guard
            .jobs
            .retain(|job| matches!(job.state, JobState::Queued | JobState::Running));
    }

    /// Stops the worker and waits for the current operation to notice.
    pub fn shutdown(&mut self) {
        {
            let mut guard = self.inner.lock().expect("download queue lock");
            guard.shutdown = true;
            for job in &guard.jobs {
                if job.state == JobState::Running {
                    job.cancel.store(true, Ordering::Release);
                }
            }
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for DownloadQueue {
    fn drop(&mut self) {
        let mut guard = self.inner.lock().expect("download queue lock");
        guard.shutdown = true;
        for job in &guard.jobs {
            if job.state == JobState::Running {
                job.cancel.store(true, Ordering::Release);
            }
        }
    }
}

fn worker_loop(
    client: SourceClient,
    staging_parent: PathBuf,
    library_override: Option<PathBuf>,
    inner: Arc<Mutex<QueueInner>>,
) {
    loop {
        let picked = {
            let mut guard = inner.lock().expect("download queue lock");
            if guard.shutdown {
                return;
            }
            let Some(job) = guard.jobs.iter_mut().find(|job| job.state == JobState::Queued) else {
                drop(guard);
                thread::sleep(Duration::from_millis(25));
                continue;
            };
            job.state = JobState::Running;
            job.done_bytes = 0;
            job.cancel.store(false, Ordering::Release);
            let id = job.id;
            let request = job.request.clone();
            let cancel = job.cancel.clone();
            job.total_bytes = request
                .product
                .revision(request.revision)
                .map(|source| source.bytes)
                .unwrap_or(0);
            (id, request, cancel)
        };
        let (id, request, cancel) = picked;
        let result = run_job(
            &client,
            &staging_parent,
            library_override.as_deref(),
            id,
            &request,
            &cancel,
            &inner,
        );
        let mut guard = inner.lock().expect("download queue lock");
        if let Some(job) = guard.jobs.iter_mut().find(|job| job.id == id) {
            match result {
                Ok(()) => {
                    job.state = JobState::Completed;
                    job.done_bytes = job.total_bytes;
                }
                Err(TransferError::Cancelled) => {
                    job.state = JobState::Cancelled;
                    job.done_bytes = 0;
                }
                Err(TransferError::Failed(message)) => {
                    job.state = JobState::Failed(message);
                }
            }
        }
    }
}

fn job_directory(staging_parent: &Path, job_id: u64) -> PathBuf {
    staging_parent.join(format!("companion-job-{job_id}"))
}

fn run_job(
    client: &SourceClient,
    staging_parent: &Path,
    library_override: Option<&Path>,
    job_id: u64,
    request: &JobRequest,
    cancel: &AtomicBool,
    inner: &Arc<Mutex<QueueInner>>,
) -> Result<(), TransferError> {
    let product = &request.product;
    let revision_text = request.revision.to_string();
    let library = match library_override {
        Some(path) => path.to_path_buf(),
        None => install::folder_path(product.kind).map_err(TransferError::Failed)?,
    };
    let target = library.join(&product.id).join(&revision_text);
    let job_dir = job_directory(staging_parent, job_id);
    if target.exists() {
        let _ = std::fs::remove_dir_all(&job_dir);
        return Err(TransferError::Failed(format!(
            "{} revision {revision_text} is already installed.",
            product.name
        )));
    }
    let product_dir = job_dir.join(&product.id);
    let revision_dir = product_dir.join(&revision_text);
    std::fs::create_dir_all(&revision_dir).map_err(|error| {
        TransferError::Failed(format!("Cannot create {}: {error}", revision_dir.display()))
    })?;

    let progress_inner = inner.clone();
    let mut progress = |done: u64, total: u64| {
        if let Ok(mut guard) = progress_inner.lock()
            && let Some(job) = guard.jobs.iter_mut().find(|job| job.id == job_id)
            && job.state == JobState::Running
        {
            job.done_bytes = done;
            job.total_bytes = total;
        }
    };
    match client.download_revision(product, request.revision, &revision_dir, cancel, &mut progress) {
        Ok(()) => {}
        Err(TransferError::Cancelled) => {
            let _ = std::fs::remove_dir_all(&job_dir);
            return Err(TransferError::Cancelled);
        }
        Err(error) => return Err(error),
    }
    if cancel.load(Ordering::Acquire) {
        let _ = std::fs::remove_dir_all(&job_dir);
        return Err(TransferError::Cancelled);
    }
    install::place_staged_revision(
        product.kind,
        &product.id,
        &revision_text,
        &revision_dir,
        &library,
    )
    .map_err(TransferError::Failed)?;
    let _ = std::fs::remove_dir_all(&job_dir);
    Ok(())
}
