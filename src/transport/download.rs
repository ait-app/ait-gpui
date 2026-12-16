//! A download uses a single-use grant from the authenticated RPC channel.
//! Stream to a temporary file beside the user's destination. Only publish
//! a complete, synchronized file, and never overwrite an existing path.
use super::*;
use http_body_util::{BodyExt, Empty};
use hyper::{Request, body::Bytes, client::conn::http1};
use hyper_util::rt::TokioIo;
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use url::Url;

const STALL: Duration = Duration::from_secs(40);

pub struct Download {
    token: String,
    pub size: u64,
    pub received: Arc<AtomicU64>,
}
impl Download {
    pub fn grant(reply: &Value) -> Result<Self> {
        let token = reply["token"]
            .as_str()
            .context("The host did not issue a download token.")?;
        ensure!(
            !token.is_empty() && token.len() <= 4096 && token.bytes().all(|b| b.is_ascii_graphic()),
            "Invalid download grant."
        );
        Ok(Self {
            size: reply["size"].as_u64().context("Missing file size.")?,
            token: token.to_owned(),
            received: Default::default(),
        })
    }

    pub async fn save(self, daemon: LocalDaemon, target: Target, path: &Path) -> Result<()> {
        let mut sink = Destination::new(path, self.size, self.received)?;
        let mut relay = None;
        match target {
            Target::Online(remote) => {
                let channel = timeout(STALL, remote.download(&self.token)).await??;
                relay_download(&channel, &mut sink).await?;
                relay = Some(channel);
            }
            _ => {
                let endpoint = daemon.endpoint(&target).await?;
                let url = download_url(endpoint.url, &self.token)?;
                if let Some(route) = endpoint.tunnel {
                    let (_process, pipe) = route.connect()?;
                    ssh_download(pipe, &url, &mut sink).await?;
                } else {
                    http_download(url, &mut sink).await?;
                }
            }
        }
        sink.finish(path).await?;
        if let Some(channel) = relay {
            // Completion is best effort after the file has been committed.
            let ack = Message::text(json!({"type":"download.complete"}).to_string());
            let _ = timeout(Duration::from_secs(3), channel.send(ack)).await;
        }
        Ok(())
    }
}

struct Destination {
    file: tokio::fs::File,
    path: tempfile::TempPath,
    expected: u64,
    count: Arc<AtomicU64>,
}
impl Destination {
    fn new(path: &Path, expected: u64, count: Arc<AtomicU64>) -> Result<Self> {
        ensure!(
            !path.try_exists()?,
            "A file already exists here. Choose a different name."
        );
        let directory = path.parent().context("Select a destination folder.")?;
        let (file, path) = tempfile::Builder::new()
            .prefix(".ait-download-")
            .tempfile_in(directory)?
            .into_parts();
        Ok(Self {
            file: tokio::fs::File::from_std(file),
            path,
            expected,
            count,
        })
    }
    fn validate(&self, status: u16, length: Option<u64>) -> Result<()> {
        ensure!(
            status == 200,
            "The host declined this download. Request a new download."
        );
        ensure!(
            length.is_none_or(|size| size == self.expected),
            "The file size changed. Try again."
        );
        Ok(())
    }
    async fn write(&mut self, bytes: &[u8]) -> Result<()> {
        let done = self.count.load(Ordering::Relaxed);
        ensure!(
            bytes.len() as u64 <= self.expected - done,
            "The file exceeded its advertised size."
        );
        self.file.write_all(bytes).await?;
        self.count
            .store(done + bytes.len() as u64, Ordering::Relaxed);
        Ok(())
    }
    async fn finish(mut self, path: &Path) -> Result<()> {
        ensure!(
            self.count.load(Ordering::Relaxed) == self.expected,
            "The download was incomplete."
        );
        self.file.flush().await?;
        self.file.sync_all().await?;
        drop(self.file);
        self.path
            .persist_noclobber(path)
            .map_err(|e| e.error)
            .context("Could not save the download without replacing an existing file.")?;
        Ok(())
    }
}

fn download_url(mut url: Url, token: &str) -> Result<Url> {
    let scheme = if url.scheme() == "wss" {
        "https"
    } else {
        "http"
    };
    url.set_scheme(scheme)
        .map_err(|_| anyhow::anyhow!("Invalid Ait host address."))?;
    let base = url
        .path()
        .strip_suffix("/v1/ws")
        .unwrap_or_default()
        .to_string();
    url.set_path(&format!("{base}/api/files/download"));
    url.query_pairs_mut().append_pair("token", token);
    Ok(url)
}

async fn http_download(url: Url, sink: &mut Destination) -> Result<()> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(STALL)
        .build()?;
    let mut response = client
        .get(url)
        .send()
        .await
        .map_err(reqwest::Error::without_url)?;
    sink.validate(response.status().as_u16(), response.content_length())?;
    while let Some(data) = response
        .chunk()
        .await
        .map_err(reqwest::Error::without_url)?
    {
        sink.write(&data).await?;
    }
    Ok(())
}

// Speak HTTP directly over an independent OpenSSH stdio tunnel. No local
// listening port or public remote HTTP endpoint is required.
async fn ssh_download<T>(pipe: T, url: &Url, sink: &mut Destination) -> Result<()>
where
    T: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut tx, connection) = http1::handshake(TokioIo::new(pipe)).await?;
    let request = Request::get(&url[url::Position::BeforePath..])
        .header(
            "Host",
            &url[url::Position::BeforeHost..url::Position::AfterPort],
        )
        .header("Connection", "close")
        .body(Empty::<Bytes>::new())?;
    tokio::spawn(connection);
    let mut response = timeout(STALL, tx.send_request(request)).await??;
    let len = response
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok()?.parse().ok());
    sink.validate(response.status().as_u16(), len)?;
    while let Some(result) = timeout(STALL, response.body_mut().frame()).await? {
        if let Ok(data) = result?.into_data() {
            sink.write(&data).await?;
        }
    }
    Ok(())
}

async fn relay_download(channel: &crate::online::Channel, sink: &mut Destination) -> Result<()> {
    // Accept contains no daemon greeting on a download session.
    let accept = timeout(STALL, channel.next()).await??;
    ensure!(accept.is_empty(), "Unexpected download response.");
    let mut headers = false;
    loop {
        let (frame, charge) = timeout(STALL, channel.receive()).await??;
        let mut finished = false;
        match frame {
            Message::Text(data) => {
                let info: Value = serde_json::from_str(&data)?;
                match info["type"].as_str() {
                    Some("download.headers") if !headers => {
                        ensure!(
                            info["status"] == 200,
                            "The online host declined this download."
                        );
                        sink.validate(200, info["content_length"].as_u64())?;
                        headers = true;
                    }
                    Some("download.end") if headers => {
                        ensure!(
                            info["bytes"] == sink.expected,
                            "Unexpected download length."
                        );
                        finished = true;
                    }
                    _ => bail!("Unexpected download message."),
                }
            }
            Message::Binary(data) if headers => sink.write(&data).await?,
            _ => bail!("Unexpected download data."),
        }
        // Return credit only after writing this chunk.
        timeout(STALL, channel.consume(charge)).await??;
        if finished {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn incomplete_or_superseded_transfers_leave_no_partial_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file");
        let mut transfer = Destination::new(&path, 4, Default::default()).unwrap();
        assert!(transfer.validate(200, Some(5)).is_err());
        assert!(transfer.validate(302, None).is_err());
        transfer.write(b"one").await.unwrap();
        assert!(transfer.write(b"more").await.is_err());
        assert!(transfer.finish(&path).await.is_err());
        assert!(!path.exists());
        let mut transfer = Destination::new(&path, 4, Default::default()).unwrap();
        transfer.write(b"test").await.unwrap();
        std::fs::write(&path, "already present").unwrap();
        assert!(transfer.finish(&path).await.is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "already present");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    }

    #[tokio::test]
    async fn cancel_while_waiting_for_data_cleans_private_staging_file() {
        use tokio::io::{AsyncReadExt, duplex};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("result");
        let progress = Arc::new(AtomicU64::new(0));
        let mut sink = Destination::new(&path, 65536, progress.clone()).unwrap();
        let (pipe, mut peer) = duplex(1024);
        let task = tokio::spawn(async move {
            let url = Url::parse("http://127.0.0.1:7316/api/files/download?token=once").unwrap();
            ssh_download(pipe, &url, &mut sink).await.unwrap();
            sink.finish(&path).await.unwrap();
        });
        let mut request = [0_u8; 512];
        assert!(peer.read(&mut request).await.unwrap() > 0);
        peer.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 65536\r\n\r\n1234")
            .await
            .unwrap();
        timeout(Duration::from_secs(3), async {
            while progress.load(Ordering::Relaxed) < 4 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn tunnel_streams_one_use_url_without_rpc_credentials() {
        use tokio::io::{AsyncReadExt, duplex};
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("from-ssh");
        let mut transfer = Destination::new(&dest, 5, Default::default()).unwrap();
        let (input, mut server) = duplex(4096);
        let url =
            download_url(Url::parse("ws://127.0.0.1:7316/v1/ws").unwrap(), "one+use").unwrap();
        let remote = tokio::spawn(async move {
            let mut bytes = vec![0u8; 4096];
            let size = server.read(&mut bytes).await.unwrap();
            let req = std::str::from_utf8(&bytes[..size]).unwrap().to_lowercase();
            assert!(req.starts_with("get /api/files/download?token=one%2buse http/1.1"));
            assert!(req.contains("host: 127.0.0.1:7316"));
            assert!(!req.contains("authorization"));
            server
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello")
                .await
                .unwrap();
        });
        ssh_download(input, &url, &mut transfer).await.unwrap();
        remote.await.unwrap();
        transfer.finish(&dest).await.unwrap();
        assert_eq!(std::fs::read(dest).unwrap(), b"hello");
        let url = download_url(Url::parse("wss://example.test/site/v1/ws").unwrap(), "t").unwrap();
        assert_eq!(
            url.as_str(),
            "https://example.test/site/api/files/download?token=t"
        );
    }
}
