//! End-to-end: launch a real `torrentngd` the way the app does (Local mode),
//! then drive the same client + SSE path the UI uses.
//!
//! Needs a built daemon. It is found via `TORRENTNGD_BIN`, else at the
//! workspace's `target/debug/torrentngd` (where `cargo build -p torrentngd`
//! puts it; the repo's sandboxed task runner does not pass custom variables
//! through). Locally the test skips when no daemon exists; under `CI` a
//! missing daemon is a failure so the test can never pass vacuously.

use std::time::Duration;

use futures_util::StreamExt;
use torrentng_desktop::api::{AddSource, ApiError, Client, SseParser};
use torrentng_desktop::backend;
use torrentng_desktop::config::LocalConfig;
use torrentng_desktop::model::{Delta, ViewSpec};

const HASH: &str = "c12fe1c06bba254a9dc9f519b335aa7c1367a88a";

async fn eventually(
    client: &Client,
    spec: &ViewSpec,
    total: usize,
) -> torrentng_desktop::model::ListResponse {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let r = client.list(spec, 0, 200, None).await.unwrap();
        if r.total == total {
            return r;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "list never reached total={total} (last {})",
            r.total
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

fn daemon_path() -> Option<String> {
    if let Ok(p) = std::env::var("TORRENTNGD_BIN") {
        return Some(p);
    }
    let name = if cfg!(windows) {
        "torrentngd.exe"
    } else {
        "torrentngd"
    };
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/debug")
        .join(name);
    p.is_file().then(|| p.display().to_string())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_engine_lifecycle_and_delta_stream() {
    let Some(bin) = daemon_path() else {
        assert!(
            std::env::var_os("CI").is_none(),
            "CI must run `cargo build -p torrentngd` before this test"
        );
        eprintln!("skipped: no torrentngd (set TORRENTNGD_BIN or build it)");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let local = LocalConfig {
        binary: bin,
        data_dir: dir.path().join("data").display().to_string(),
        download_dir: dir.path().join("dl").display().to_string(),
        listen_port: 0,
        ..LocalConfig::default()
    };

    let engine = backend::start(&local)
        .await
        .expect("engine starts and becomes healthy");
    assert!(engine.url.starts_with("http://127.0.0.1:"), "loopback only");

    // A wrong token is rejected, the right one is accepted.
    let bad = Client::new(&engine.url, "wrong").unwrap();
    assert_eq!(bad.verify().await, Err(ApiError::Unauthorized));
    let client = Client::new(&engine.url, &engine.token).unwrap();
    client.verify().await.expect("token accepted");

    // Empty library; remember the revision the SSE stream will resume from.
    let spec = ViewSpec::default();
    let first = client.list(&spec, 0, 200, None).await.unwrap();
    assert_eq!(first.total, 0);

    // Open the delta stream *before* the change so we observe it live.
    let resp = client.events(first.snapshot).await.expect("sse opens");
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Delta>();
    let reader = tokio::spawn(async move {
        let mut parser = SseParser::default();
        let mut stream = resp.bytes_stream();
        while let Some(Ok(chunk)) = stream.next().await {
            for ev in parser.feed(&chunk) {
                if ev.event == "torrent_delta" {
                    if let Ok(d) = serde_json::from_str::<Delta>(&ev.data) {
                        let _ = tx.send(d);
                    }
                }
            }
        }
    });

    let magnet = format!("magnet:?xt=urn:btih:{HASH}&dn=desktop-roundtrip");
    client
        .add(AddSource::Magnet(magnet), "", false)
        .await
        .expect("magnet accepted");

    let delta = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let d = rx.recv().await.expect("stream stays open");
            if d.torrents.iter().any(|t| t.info_hash == HASH) {
                return d;
            }
        }
    })
    .await
    .expect("delta for the new torrent arrives over SSE");
    assert!(
        !delta.snapshot,
        "resuming from a revision must not resend the library"
    );

    // The daemon serves list snapshots up to ~750 ms old; wait for it.
    let after = eventually(&client, &spec, 1).await;
    assert_eq!(after.torrents[0].info_hash, HASH);

    let detail = client.detail(HASH).await.unwrap();
    assert_eq!(detail.summary.info_hash, HASH);

    let live = client.live(&[HASH.to_owned()]).await.unwrap();
    assert_eq!(live.len(), 1);
    client.transfer_info().await.unwrap();
    let original = client.rates().await.unwrap();
    let mut updated = original;
    updated.speed_limits_mode = true;
    updated.upload_limit = 8192;
    client.set_rates(updated).await.unwrap();
    assert_eq!(client.rates().await.unwrap(), updated);
    client.set_rates(original).await.unwrap();
    client.order(&[HASH.to_owned()], "top").await.unwrap();
    client.facets().await.unwrap();
    client.transitions().await.unwrap();

    client.action(HASH, "stop").await.unwrap();
    client.action(HASH, "start").await.unwrap();

    // Server-side filtering narrows the page.
    let none = ViewSpec {
        filter: "no-such-name".into(),
        ..ViewSpec::default()
    };
    assert_eq!(client.list(&none, 0, 200, None).await.unwrap().total, 0);

    client.remove(HASH, false).await.unwrap();
    eventually(&client, &spec, 0).await;
    let raw = b"d4:infod5:filesld6:lengthi16384e4:pathl5:a.bineed6:lengthi16384e4:pathl5:b.bineee4:name6:Review12:piece lengthi16384e6:pieces40:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa7:privatei1eee";
    let staged = client
        .stage(
            AddSource::File {
                name: "review.torrent".into(),
                bytes: raw.to_vec(),
            },
            "",
            true,
            true,
        )
        .await
        .unwrap();
    let mut review = client.detail(&staged).await.unwrap();
    assert_eq!(review.summary.state, "paused");
    let advice = client.diagnosis(&staged).await.unwrap();
    assert!(advice.explain(&review, 0).contains("paused"));
    let mut changed = review.clone();
    changed.summary.state = "checking".into();
    assert!(advice.explain(&changed, 0).contains("changed"));
    assert_eq!(review.files.len(), 2);
    review.files[1].priority = 0;
    client
        .apply_selection(&staged, &review.files, false)
        .await
        .unwrap();
    let paused = client.detail(&staged).await.unwrap();
    assert_eq!(paused.files[1].priority, 0);
    assert_eq!(paused.summary.state, "paused");
    use torrentng_desktop::editor::Operation::*;
    let mut old = client.editor(&staged).await.unwrap();
    old.op = Category;
    old.value = "old category".into();
    let mut edit = old.clone();
    edit.value = "Examples".into();
    client.apply_edit(&edit).await.unwrap();
    assert_eq!(
        client
            .detail(&staged)
            .await
            .unwrap()
            .summary
            .category
            .as_deref(),
        Some("Examples")
    );
    assert!(client
        .apply_edit(&old)
        .await
        .unwrap_err()
        .to_string()
        .contains("changed"));
    let mut edit = client.editor(&staged).await.unwrap();
    edit.op = Rename;
    edit.value = "My display name".into();
    client.apply_edit(&edit).await.unwrap();
    assert_eq!(
        client.detail(&staged).await.unwrap().summary.name,
        "My display name"
    );
    let mut edit = client.editor(&staged).await.unwrap();
    edit.op = AddTag;
    edit.value = "archive".into();
    client.apply_edit(&edit).await.unwrap();
    assert_eq!(
        client.detail(&staged).await.unwrap().summary.tags,
        ["archive"]
    );
    edit = client.editor(&staged).await.unwrap();
    edit.op = DropTag;
    client.apply_edit(&edit).await.unwrap();
    assert!(client
        .detail(&staged)
        .await
        .unwrap()
        .summary
        .tags
        .is_empty());
    edit = client.editor(&staged).await.unwrap();
    edit.op = AddTracker;
    edit.value = "http://127.0.0.1:39592/private-test/announce".into();
    assert!(!format!("{edit:?}").contains("private-test"));
    client.apply_edit(&edit).await.unwrap();
    assert_eq!(client.detail(&staged).await.unwrap().trackers, [edit.value]);
    edit = client.editor(&staged).await.unwrap();
    edit.op = ChangeTracker;
    edit.value = "http://127.0.0.1:39592/second/announce".into();
    client.apply_edit(&edit).await.unwrap();
    assert_eq!(client.detail(&staged).await.unwrap().trackers, [edit.value]);
    edit = client.editor(&staged).await.unwrap();
    edit.op = DropTracker;
    assert!(client
        .apply_edit(&edit)
        .await
        .unwrap_err()
        .to_string()
        .contains("last private"));
    edit = client.editor(&staged).await.unwrap();
    edit.op = Move;
    edit.value = dir.path().join("dl").join("archive").display().to_string();
    std::fs::create_dir_all(&edit.value).unwrap();
    client.apply_edit(&edit).await.unwrap();
    assert_eq!(
        client.detail(&staged).await.unwrap().summary.save_path,
        edit.value
    );
    assert!(client
        .impact(std::slice::from_ref(&staged))
        .await
        .unwrap()
        .can_delete());
    client.remove(&staged, false).await.unwrap();

    reader.abort();
    // Graceful stop must return promptly (SIGTERM path), not hit the 15s kill.
    let t = std::time::Instant::now();
    engine.stop().await;
    assert!(
        t.elapsed() < Duration::from_secs(14),
        "engine shut down gracefully"
    );
}
