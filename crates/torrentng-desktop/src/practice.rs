//! Disposable private magnet exercise. No interpreter, external tracker or library.
use crate::{
    api::{AddSource, ApiError, Client},
    backend::{self, LocalEngine},
    config::LocalConfig,
};
use std::{
    path::Path,
    sync::{
        atomic::{AtomicU16, AtomicUsize, Ordering::SeqCst},
        Arc,
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::sleep,
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
const PIECE: usize = 16384;
// SHA-1 of three 16 KiB pieces filled with byte values 1, 2 and 3.
const HASHES: [u8; 60] = [
    25, 229, 220, 52, 237, 167, 156, 163, 238, 115, 134, 11, 97, 182, 97, 133, 20, 155, 111, 180,
    215, 78, 95, 126, 190, 82, 163, 237, 70, 139, 160, 140, 91, 106, 239, 172, 205, 28, 168, 143,
    26, 236, 116, 30, 150, 37, 103, 91, 112, 232, 148, 56, 100, 10, 156, 47, 120, 52, 119, 169,
];

fn torrent(url: &str) -> AddSource {
    let mut bytes=format!("d8:announce{}:{url}4:infod5:filesld6:lengthi32768e4:pathl5:a.bineed6:lengthi16384e4:pathl5:b.bineee4:name8:Practice12:piece lengthi16384e6:pieces60:",url.len()).into_bytes();
    bytes.extend_from_slice(&HASHES);
    bytes
        .extend_from_slice(format!("7:privatei1e6:source64:{}ee", backend::new_token()).as_bytes());
    AddSource::File {
        name: "practice.torrent".into(),
        bytes,
    }
}

#[derive(Default)]
struct Tracker {
    seed: AtomicU16,
    receiver: AtomicU16,
    completions: AtomicUsize,
}
impl Tracker {
    async fn serve(&self, mut stream: TcpStream, token: &str) -> Result<()> {
        let mut data = [0; 8192];
        let mut n = 0;
        while n < data.len() && !data[..n].windows(4).any(|w| w == b"\r\n\r\n") {
            let bytes = stream.read(&mut data[n..]).await?;
            if bytes == 0 {
                return Ok(());
            }
            n += bytes;
        }
        let request = std::str::from_utf8(&data[..n])?
            .lines()
            .next()
            .ok_or("Missing request")?;
        let url = request.split_whitespace().nth(1).ok_or("Missing path")?;
        let (path, query) = url.split_once('?').ok_or("Missing query")?;
        if path != format!("/{token}/announce") {
            return Ok(());
        }
        let field = |name: &str| {
            query
                .split('&')
                .filter_map(|s| s.split_once('='))
                .find(|(k, _)| *k == name)
                .map(|(_, v)| v)
        };
        let port = field("port").ok_or("Missing port")?.parse::<u16>()?;
        if port == 0 {
            return Ok(());
        }
        let mut body = b"d8:completei1e10:incompletei1e8:intervali15e5:peers".to_vec();
        let mut seed = self.seed.load(SeqCst);
        let receiver = self.receiver.load(SeqCst);
        if seed == 0 && field("left") == Some("0") && port != receiver {
            seed = port;
            self.seed.store(seed, SeqCst);
        }
        if port == receiver && seed != 0 {
            if field("event") == Some("completed")
                && field("left") == Some("0")
                && field("downloaded") == Some("49152")
            {
                self.completions.fetch_add(1, SeqCst);
            }
            body.extend_from_slice(b"6:\x7f\x00\x00\x01");
            body.extend_from_slice(&seed.to_be_bytes());
        } else if port == seed && receiver != 0 {
            // The private seed accepts inbound traffic only from peers
            // explicitly authorized by the tracker's own response.
            body.extend_from_slice(b"6:\x7f\x00\x00\x01");
            body.extend_from_slice(&receiver.to_be_bytes());
        } else {
            return Ok(());
        }
        body.push(b'e');
        stream
            .write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                    body.len()
                )
                .as_bytes(),
            )
            .await?;
        stream.write_all(&body).await?;
        Ok(())
    }
}
async fn wait(
    api: &Client,
    key: &str,
    label: &str,
    ready: impl Fn(&crate::model::TorrentDetail) -> bool,
) -> Result<crate::model::TorrentDetail> {
    for _ in 0..250 {
        let item = api.detail(key).await?;
        if ready(&item) {
            return Ok(item);
        }
        sleep(Duration::from_millis(120)).await;
    }
    Err(format!("Timed out waiting for {label}.").into())
}
fn api(e: &LocalEngine) -> Result<Client> {
    Ok(Client::new(&e.url, &e.token)?)
}
async fn exercise(binary: &str, mut output: impl FnMut(String)) -> Result<()> {
    let root = tempfile::tempdir()?;
    let base = root.path().canonicalize()?;
    let local = |name: &str| LocalConfig {
        binary: binary.into(),
        listen_port: 0,
        data_dir: base.join(name).display().to_string(),
        download_dir: base.join(name).join("data").display().to_string(),
        ..Default::default()
    };
    let sender = local("sender");
    let receiver = local("receiver");
    let original = Path::new(&sender.download_dir).join("Practice");
    std::fs::create_dir_all(&original)?;
    let a = [vec![1; PIECE], vec![2; PIECE]].concat();
    let b = vec![3; PIECE];
    std::fs::write(original.join("a.bin"), &a)?;
    std::fs::write(original.join("b.bin"), &b)?;
    let received = Path::new(&receiver.download_dir).join("Practice");
    let first = received.join("a.bin");
    let second = received.join("b.bin");
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let token = backend::new_token();
    let url = format!("http://{}/{token}/announce", listener.local_addr()?);
    let state = Arc::new(Tracker::default());
    let tracker = Arc::clone(&state);
    let task = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let _ =
                tokio::time::timeout(Duration::from_secs(2), tracker.serve(stream, &token)).await;
        }
    });
    let seed = backend::launch(&sender, true).await?;
    let source = api(&seed)?;
    let download = backend::launch(&receiver, true).await?;
    let client = api(&download)?;
    state.receiver.store(client.peer_port().await?, SeqCst);
    let key = source
        .stage(torrent(&url), &sender.download_dir, false, false)
        .await?;
    source.action(&key, "recheck").await?;
    wait(&source, &key, "seed verification", |d| {
        d.summary.amount_left == 0
    })
    .await?;
    source.action(&key, "start").await?;
    wait(&source, &key, "private tracker", |d| {
        d.summary.state == "seeding" && state.seed.load(SeqCst) != 0
    })
    .await?;
    output("1/5  Verified the sample files in a temporary library.".into());

    let tracker_url = url.replace(':', "%3A").replace('/', "%2F");
    let magnet = format!("magnet:?xt=urn:btih:{key}&tr={tracker_url}");
    if client
        .stage(
            AddSource::Magnet(magnet),
            &receiver.download_dir,
            false,
            true,
        )
        .await?
        != key
    {
        return Err("Wrong magnet identity.".into());
    }
    let mut files = wait(&client, &key, "magnet file list", |d| {
        d.summary.state == "paused" && d.files.len() == 2
    })
    .await?
    .files;
    if first.exists() || second.exists() {
        return Err("Payload arrived before review.".into());
    }
    files[1].priority = 0;
    client.apply_selection(&key, &files, true).await?;
    wait(&client, &key, "selected data", |d| {
        d.summary.amount_left == 0 && !d.summary.finalizing && first.exists()
    })
    .await?;
    if std::fs::read(&first)? != a || second.exists() || state.completions.load(SeqCst) != 0 {
        return Err("Selection or verification failed.".into());
    }
    output("2/5  Downloaded one file. The skipped file is absent.".into());
    download.stop().await;

    let resumed = backend::launch(&receiver, true).await?;
    let client = api(&resumed)?;
    state.receiver.store(client.peer_port().await?, SeqCst);
    let files = wait(&client, &key, "saved selection", |d| {
        d.summary.amount_left == 0 && d.files.len() == 2
    })
    .await?
    .files;
    if files[1].priority != 0 || second.exists() {
        return Err("Restart lost the selection.".into());
    }
    client.file_priority(&key, files[1].file_index, 1).await?;
    wait(&client, &key, "second file and tracker confirmation", |d| {
        d.summary.amount_left == 0 && state.completions.load(SeqCst) == 1
    })
    .await?;
    if std::fs::read(&second)? != b {
        return Err("Second file differs.".into());
    }
    output("3/5  Restored the selection, finished both files and confirmed completion.".into());
    resumed.stop().await;

    let restarted = backend::launch(&receiver, true).await?;
    let client = api(&restarted)?;
    state.receiver.store(client.peer_port().await?, SeqCst);
    wait(&client, &key, "saved progress", |d| {
        d.summary.amount_left == 0
    })
    .await?;
    output("4/5  Reopened the finished download after a restart.".into());
    client
        .stage(torrent(&url), &receiver.download_dir, false, false)
        .await?;
    if client
        .impact(std::slice::from_ref(&key))
        .await?
        .shared_files
        != 2
        || !matches!(
            client.remove(&key, true).await,
            Err(ApiError::Http {
                status: 400 | 409,
                ..
            })
        )
    {
        return Err("Shared file protection failed.".into());
    }
    if std::fs::read(&first)? != a
        || std::fs::read(&second)? != b
        || state.completions.load(SeqCst) != 1
    {
        return Err("Final verification failed.".into());
    }
    restarted.stop().await;
    seed.stop().await;
    task.abort();
    root.close()?;
    output("5/5  Shared deletion blocked. Temporary libraries removed.".into());
    Ok(())
}
pub fn run(binary: &str, output: impl FnMut(String)) -> std::result::Result<bool, String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    rt.block_on(exercise(binary, output))
        .map_err(|e| e.to_string())?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    #[test]
    fn native_practice() {
        let Ok(binary) = std::env::var("TORRENTNGD_BIN") else {
            return;
        };
        let mut steps = vec![];
        super::run(&binary, |line| {
            println!("{line}");
            steps.push(line)
        })
        .unwrap();
        assert_eq!(steps.len(), 5);
    }
}
