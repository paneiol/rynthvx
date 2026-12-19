//! Local-network library source (Phase 7): a small PC companion serving
//! explicitly shared voice/instrument library folders over Wi-Fi, plus the
//! client and batch queue the app uses to browse and download product
//! revisions.
//!
//! All endpoints are plain HTTP/1.1 on the local network and require the
//! pairing token for anything except `/v1/health`. The server never accepts
//! filesystem paths from clients; it only serves files listed in its catalog.

pub mod catalog;
pub mod client;
pub mod http;
pub mod protocol;
pub mod queue;
pub mod server;

pub use client::{SourceClient, TransferError};
pub use protocol::{
    PROTOCOL_VERSION, ServerInfo, SourceCatalog, SourceFile, SourceProduct, SourceRevision,
    format_token, generate_token, normalize_token,
};
pub use queue::{DownloadQueue, JobState, JobView};
pub use server::{ServerHandle, ServerState};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synthesis::install::Kind;
    use crate::synthesis::voice::VoiceRevision;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::AtomicBool;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    // 12-byte DNNI magic header identifying an instrument model.
    const INSTRUMENT_DNNI: &[u8] = &[255, 0, 202, 127, 4, 0, 0, 0, 140, 0, 0, 0];
    const PRODUCT_ID: &str = "00000000-0000-4000-8000-0000000000a1";

    fn temp_root(label: &str) -> PathBuf {
        let unique = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("rynthvx-companion-{label}-{unique}"));
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn fixture(root: &PathBuf) -> PathBuf {
        let shared = root.join("shared");
        let product = shared
            .join("Instruments")
            .join(PRODUCT_ID);
        let revision = product.join("201");
        fs::create_dir_all(revision.join("sub dir")).unwrap();
        fs::write(revision.join("model.dnni"), INSTRUMENT_DNNI).unwrap();
        fs::write(revision.join("sub dir/notes.txt"), b"instrument notes").unwrap();
        shared
    }

    #[test]
    fn catalog_exposes_canonical_products_and_hashes_every_file() {
        let root = temp_root("catalog");
        let shared = fixture(&root);
        let token = generate_token();
        let state = ServerState::new("Test PC", &token, &[shared]);
        let catalog = state.catalog();
        assert_eq!(catalog.products.len(), 1);
        let product = &catalog.products[0];
        assert_eq!(product.kind, Kind::Instrument);
        assert_eq!(product.id, PRODUCT_ID);
        assert_eq!(product.revisions.len(), 1);
        let revision = &product.revisions[0];
        assert_eq!(revision.revision, "201".parse::<VoiceRevision>().unwrap());
        let paths: Vec<&str> = revision.files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(paths, ["model.dnni", "sub dir/notes.txt"]);
        assert_eq!(revision.bytes, 12 + 16);
        let expected = blake3::hash(b"instrument notes").to_hex().to_string();
        assert_eq!(revision.files[1].blake3, expected);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn client_server_round_trip_downloads_resumes_and_verifies() {
        let root = temp_root("roundtrip");
        let shared = fixture(&root);
        let token = generate_token();
        let state = ServerState::new("Test PC", &token, &[shared]);
        let mut handle = server::start("127.0.0.1:0", state).unwrap();
        let port = handle.local_addr().port();
        let client = SourceClient::new("127.0.0.1", port, &format_token(&token));

        assert_eq!(client.health().unwrap().protocol, PROTOCOL_VERSION);
        let catalog = client.catalog().unwrap();
        assert_eq!(catalog.products.len(), 1);
        let product = catalog.products[0].clone();
        let revision = product.revisions[0].revision;

        // Wrong pairing code is rejected.
        let wrong = SourceClient::new("127.0.0.1", port, "WRONGCODE");
        assert!(wrong.catalog().unwrap_err().contains("Pairing code"));

        // Download all files into a staging folder.
        let staging = root.join("stage");
        let cancel = AtomicBool::new(false);
        let mut reports = Vec::new();
        client
            .download_revision(
                &product,
                revision,
                &staging,
                &cancel,
                &mut |done, total| reports.push((done, total)),
            )
            .unwrap();
        assert_eq!(
            fs::read(staging.join("sub dir/notes.txt")).unwrap(),
            b"instrument notes"
        );
        assert_eq!(reports.last(), Some(&(28, 28)));

        // A partial `.part` resumes with a range request instead of restarting.
        let resumed_dir = root.join("resumed");
        let file = product.revisions[0]
            .files
            .iter()
            .find(|file| file.path == "sub dir/notes.txt")
            .unwrap();
        let destination = resumed_dir.join("sub dir/notes.txt");
        fs::create_dir_all(destination.parent().unwrap()).unwrap();
        let part = destination.with_file_name("notes.txt.part");
        fs::write(&part, &b"instrument notes"[..8]).unwrap();
        let mut final_progress = 0;
        client
            .download_file(
                &product,
                revision,
                file,
                &destination,
                &cancel,
                &mut |done, _total| final_progress = done,
            )
            .unwrap();
        assert_eq!(final_progress, 16);
        assert_eq!(fs::read(&destination).unwrap(), b"instrument notes");
        assert!(!part.exists());

        // A tampered checksum is rejected and leaves no finished file.
        let mut corrupt = file.clone();
        corrupt.blake3 = "0".repeat(64);
        let bad_destination = root.join("bad/notes.txt");
        let error = client
            .download_file(&product, revision, &corrupt, &bad_destination, &cancel, &mut |_, _| {})
            .unwrap_err();
        assert!(error.to_string().contains("Checksum mismatch"), "{error}");
        assert!(!bad_destination.exists());
        assert!(!bad_destination.with_file_name("notes.txt.part").exists());

        handle.stop();
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn large_file_download_survives_a_full_send_buffer() {
        let root = temp_root("large");
        let shared = fixture(&root);
        // A payload far larger than any socket send buffer. On Windows the
        // accepted connection used to inherit the listener's non-blocking
        // mode, so `write_all` failed with WSAEWOULDBLOCK once the buffer
        // filled and downloads were cut off after a few hundred KiB.
        let revision_dir = shared.join("Instruments").join(PRODUCT_ID).join("201");
        let mut payload = INSTRUMENT_DNNI.to_vec();
        payload.extend((0..4_000_000u32).map(|index| (index % 251) as u8));
        fs::write(revision_dir.join("model.dnni"), &payload).unwrap();

        let token = generate_token();
        let state = ServerState::new("Test PC", &token, &[shared]);
        let mut handle = server::start("127.0.0.1:0", state).unwrap();
        let port = handle.local_addr().port();
        let client = SourceClient::new("127.0.0.1", port, &format_token(&token));
        let catalog = client.catalog().unwrap();
        let product = catalog.products[0].clone();
        let revision = product.revisions[0].revision;
        let file = product.revisions[0]
            .files
            .iter()
            .find(|file| file.path == "model.dnni")
            .unwrap();
        assert_eq!(file.size, payload.len() as u64);

        let staging = root.join("large-stage");
        let cancel = AtomicBool::new(false);
        let mut last = (0, 0);
        client
            .download_revision(
                &product,
                revision,
                &staging,
                &cancel,
                &mut |done, total| last = (done, total),
            )
            .unwrap();
        assert_eq!(last, (product.revisions[0].bytes, product.revisions[0].bytes));
        assert_eq!(fs::read(staging.join("model.dnni")).unwrap(), payload);

        handle.stop();
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn queue_downloads_and_installs_into_the_library() {
        let root = temp_root("queue");
        let shared = fixture(&root);
        let token = generate_token();
        let state = ServerState::new("Test PC", &token, &[shared]);
        let mut handle = server::start("127.0.0.1:0", state).unwrap();
        let port = handle.local_addr().port();
        let client = SourceClient::new("127.0.0.1", port, &token);
        let product = client.catalog().unwrap().products[0].clone();
        let revision = product.revisions[0].revision;
        let staging = root.join("Imports");
        let library = root.join("library");
        let mut queue = DownloadQueue::new(client, staging.clone(), Some(library.clone()));
        let job_id = queue.enqueue(product.clone(), revision);

        let deadline = Instant::now() + Duration::from_secs(20);
        let state_now = loop {
            let view = queue
                .snapshot()
                .into_iter()
                .find(|view| view.id == job_id)
                .unwrap();
            if !matches!(view.state, JobState::Queued | JobState::Running) {
                break view.state;
            }
            assert!(Instant::now() < deadline, "queue job did not finish");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(state_now, JobState::Completed);
        let installed = library.join(PRODUCT_ID).join("201");
        assert_eq!(fs::read(installed.join("model.dnni")).unwrap(), INSTRUMENT_DNNI);
        assert_eq!(
            fs::read(installed.join("sub dir/notes.txt")).unwrap(),
            b"instrument notes"
        );
        assert!(!staging.join("companion-job-1").exists());

        // Installing the same revision again is refused without downloading.
        let duplicate = queue.enqueue(product, revision);
        let deadline = Instant::now() + Duration::from_secs(20);
        let state_now = loop {
            let view = queue.snapshot().into_iter().find(|job| job.id == duplicate).unwrap();
            if !matches!(view.state, JobState::Queued | JobState::Running) {
                break view.state;
            }
            assert!(Instant::now() < deadline, "duplicate job did not finish");
            std::thread::sleep(Duration::from_millis(20));
        };
        match state_now {
            JobState::Failed(message) => assert!(message.contains("already installed"), "{message}"),
            other => panic!("expected Failed, got {other:?}"),
        }
        queue.shutdown();
        handle.stop();
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cancellation_removes_staging_and_can_be_retried() {
        let root = temp_root("cancel");
        let shared = fixture(&root);
        let token = generate_token();
        let state = ServerState::new("Test PC", &token, &[shared]);
        let mut handle = server::start("127.0.0.1:0", state).unwrap();
        let port = handle.local_addr().port();
        let client = SourceClient::new("127.0.0.1", port, &token);
        let product = client.catalog().unwrap().products[0].clone();
        let revision = product.revisions[0].revision;
        let staging = root.join("Imports");
        let library = root.join("library");
        let mut queue = DownloadQueue::new(client, staging.clone(), Some(library.clone()));
        let job_id = queue.enqueue(product, revision);
        // Cancel immediately: either it was still queued, or the worker stops
        // and removes its staging folder.
        queue.cancel(job_id);
        let deadline = Instant::now() + Duration::from_secs(20);
        let state_now = loop {
            let view = queue.snapshot().into_iter().find(|view| view.id == job_id).unwrap();
            if !matches!(view.state, JobState::Queued | JobState::Running) {
                break view.state;
            }
            assert!(Instant::now() < deadline, "cancelled job did not finish");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(state_now, JobState::Cancelled);
        assert!(!staging.join("companion-job-1").exists());
        assert!(!library.join(PRODUCT_ID).exists());

        // Retrying after cancellation downloads and installs normally.
        queue.retry(job_id);
        let deadline = Instant::now() + Duration::from_secs(20);
        let state_now = loop {
            let view = queue.snapshot().into_iter().find(|view| view.id == job_id).unwrap();
            if !matches!(view.state, JobState::Queued | JobState::Running) {
                break view.state;
            }
            assert!(Instant::now() < deadline, "retried job did not finish");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(state_now, JobState::Completed);
        assert!(library.join(PRODUCT_ID).join("201/model.dnni").is_file());
        queue.shutdown();
        handle.stop();
        let _ = fs::remove_dir_all(&root);
    }
}
