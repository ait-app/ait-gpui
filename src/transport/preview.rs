//! A workspace preview makes exactly one HTTP request over a dedicated,
//! authenticated Ait connection. The URL is never handed to a local HTTP
//! client, DNS resolver or WebView. Closing the tab drops the connection
//! and all outstanding reads, writes and the daemon's TCP subscription.
use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use http_body_util::{BodyExt, Empty};
use hyper::{Request, body::Bytes, client::conn::http1, header};
use hyper_util::rt::TokioIo;
use std::sync::Arc;
use tokio::io::{self, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use url::{Position, Url};

const OPEN: &str = "browser.tunnel.open";
const READ: &str = "browser.tunnel.read";
const WRITE: &str = "browser.tunnel.write";
pub const METHODS: [&str; 3] = [OPEN, READ, WRITE];
const CHUNK: usize = 64 * 1024;
const LIMIT: usize = 2 * 1024 * 1024;

pub struct Response {
    pub status: u16,
    pub content_type: String,
    pub location: Option<String>,
    pub bytes: Vec<u8>,
}

pub async fn fetch(
    daemon: LocalDaemon,
    target: Target,
    server: &str,
    url: &Url,
) -> Result<Response> {
    ensure!(
        !matches!(&target,Target::Online(remote) if remote.share().is_some()),
        "Only the workspace owner can open a remote preview."
    );
    ensure!(
        !server.is_empty()
            && matches!(url.scheme(), "http" | "https")
            && url.username().is_empty()
            && url.password().is_none()
            && url.has_host()
            && url.as_str().len() <= 16_384,
        "Enter a valid HTTP or HTTPS address."
    );
    let host = url.host_str().unwrap().trim_matches(['[', ']']);
    let port = url
        .port_or_known_default()
        .filter(|p| *p != 0)
        .context("Invalid port")?;
    timeout(Duration::from_secs(60), async {
        let (mut client, events) = Client::start(&Handle::current(), daemon, target);
        let info = match events.recv().await? {
            Event::Connected(info) => info,
            Event::Disconnected(reason) => bail!("{reason}"),
            _ => bail!("Missing preview host handshake"),
        };
        ensure!(
            info.id == server,
            "The workspace host changed. Reconnect before loading a page."
        );
        ensure!(
            METHODS.iter().all(|m| info.supports(m)),
            "This host does not support browser previews."
        );
        let open = client.request(OPEN, json!({"host":host,"port":port}))?;
        let (id, reply) = response(&events).await?;
        ensure!(id == open, "Unexpected browser response");
        let lease = reply["subscriptionId"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 256)
            .context("The host did not open a browser stream")?;
        let (socket, pipe) = io::duplex(CHUNK * 2);
        let http = request(socket, url, host);
        tokio::pin!(http);
        tokio::select! {
            reply = &mut http => reply,
            result = relay(&mut client, &events, pipe, lease) => {
                result?;
                http.await
            }
        }
    })
    .await
    .context("Timed out waiting for the workspace preview")?
}

async fn response(events: &Receiver<Event>) -> Result<(u64, Value)> {
    loop {
        match events.recv().await? {
            Event::Response(id, data) => return Ok((id, data.map_err(anyhow::Error::msg)?)),
            Event::Disconnected(reason) => bail!("{reason}"),
            Event::Latency(_) | Event::Push(_, _) => (),
            _ => bail!("Unexpected event on the browser connection"),
        }
    }
}

/// One read and at most one acknowledged write per direction. TLS negotiation
/// can require several writes before the server sends its first byte.
async fn relay(
    client: &mut Client,
    events: &Receiver<Event>,
    mut pipe: io::DuplexStream,
    lease: &str,
) -> Result<()> {
    let read = || json!({"subscriptionId": lease});
    let mut receiving = client.request(READ, read())?;
    let mut sending = None;
    let mut complete = false;
    let mut buffer = vec![0; CHUNK];
    loop {
        tokio::select! {
            n = pipe.read(&mut buffer), if sending.is_none() && !complete => {
                let n = n?;
                complete = n == 0;
                sending = Some(client.request(WRITE, json!({"subscriptionId":lease,"dataBase64":STANDARD.encode(&buffer[..n]), "eof":complete}))?);
            }
            event = response(events) => {
                let (id, data) = event?;
                if id == receiving {
                    let encoded = data["dataBase64"].as_str().context("Missing browser data")?;
                    ensure!(encoded.len() <= CHUNK.div_ceil(3)*4, "Oversized browser data");
                    let bytes = STANDARD.decode(encoded)?;
                    ensure!(bytes.len() <= CHUNK, "Oversized browser frame");
                    pipe.write_all(&bytes).await?;
                    if data["eof"].as_bool().context("Incomplete browser frame")? {
                        pipe.shutdown().await?;
                        return Ok(());
                    }
                    receiving = client.request(READ, read())?;
                } else {
                    ensure!(Some(id) == sending, "Unexpected browser acknowledgement");
                    sending = None;
                }
            }
        }
    }
}

async fn request(socket: io::DuplexStream, url: &Url, host: &str) -> Result<Response> {
    if url.scheme() == "https" {
        let name = rustls::pki_types::ServerName::try_from(host.to_owned())?;
        let roots =
            rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
        let secure = tokio_rustls::TlsConnector::from(Arc::new(tls))
            .connect(name, socket)
            .await
            .context("Could not establish a trusted HTTPS connection")?;
        exchange(secure, url).await
    } else {
        exchange(socket, url).await
    }
}

async fn exchange(
    io: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
    url: &Url,
) -> Result<Response> {
    let (mut sender, connection) = http1::Builder::new()
        .max_buf_size(CHUNK)
        .handshake(TokioIo::new(io))
        .await?;
    let request = Request::get(&url[Position::BeforePath..Position::AfterQuery])
        .header(
            header::HOST,
            &url[Position::BeforeHost..Position::AfterPort],
        )
        .header(
            header::USER_AGENT,
            concat!("Ait-GPUI/", env!("CARGO_PKG_VERSION")),
        )
        .header(
            header::ACCEPT,
            "text/html,application/json,text/plain,image/*;q=0.8,*/*;q=0.2",
        )
        .header(header::ACCEPT_ENCODING, "identity")
        .header(header::CONNECTION, "close")
        .body(Empty::<Bytes>::new())?;
    let receive = async move {
        let reply = sender.send_request(request).await?;
        let status = reply.status().as_u16();
        let get = |name| reply.headers().get(name).and_then(|v| v.to_str().ok());
        ensure!(
            get(header::CONTENT_ENCODING).is_none_or(|s| s.eq_ignore_ascii_case("identity")),
            "Compressed responses cannot be previewed."
        );
        ensure!(
            get(header::CONTENT_LENGTH)
                .and_then(|s| s.parse::<u64>().ok())
                .is_none_or(|n| n <= LIMIT as u64),
            "The page exceeds the 2 MiB preview limit."
        );
        let content_type = get(header::CONTENT_TYPE)
            .unwrap_or("application/octet-stream")
            .to_owned();
        let location = reply
            .status()
            .is_redirection()
            .then(|| get(header::LOCATION).map(String::from))
            .flatten();
        let mut body = reply.into_body();
        let mut bytes = Vec::new();
        while let Some(frame) = body.frame().await {
            if let Ok(chunk) = frame?.into_data() {
                ensure!(
                    bytes.len() + chunk.len() <= LIMIT,
                    "The page exceeds the 2 MiB preview limit."
                );
                bytes.extend_from_slice(&chunk);
            }
        }
        Ok(Response {
            status,
            content_type,
            location,
            bytes,
        })
    };
    tokio::pin!(receive);
    tokio::select! {
        result = &mut receive => result,
        ended = connection => {
            ended?;
            receive.await
        }
    }
}

#[cfg(test)]
pub(super) async fn verify(target: Target, server: &str) {
    use tokio::net::TcpListener;
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = origin.local_addr().unwrap().port();
    let url = Url::parse(&format!(
        "http://preview.localhost:{port}/status?mode=full#not-sent"
    ))
    .unwrap();
    // This name only resolves inside the Ait host. A host mismatch must
    // terminate before it ever asks the daemon to connect to the destination.
    let err = fetch(LocalDaemon::default(), target.clone(), "wrong-host", &url)
        .await
        .err()
        .unwrap();
    assert!(err.to_string().contains("host changed"), "{err}");
    assert!(
        timeout(Duration::from_millis(100), origin.accept())
            .await
            .is_err()
    );
    let page = tokio::spawn(async move {
        let (mut peer, _) = origin.accept().await.unwrap();
        let mut request = vec![];
        while !request.ends_with(b"\r\n\r\n") && request.len() < 16_384 {
            request.push(peer.read_u8().await.unwrap());
        }
        let request = String::from_utf8(request).unwrap().to_lowercase();
        assert!(request.starts_with("get /status?mode=full http/1.1\r\n"));
        assert!(request.contains(&format!("\r\nhost: preview.localhost:{port}\r\n")));
        assert!(!request.contains("authorization") && !request.contains("cookie"));
        peer.write_all(b"HTTP/1.1 307 Temporary Redirect\r\nContent-Length: 230000\r\nContent-Type: text/plain\r\nLocation: /second\r\nConnection: close\r\n\r\n").await.unwrap();
        peer.write_all(&vec![b'x'; 230_000]).await.unwrap();
        peer.shutdown().await.unwrap();
        assert!(
            timeout(Duration::from_millis(100), origin.accept())
                .await
                .is_err()
        );
    });
    let result = fetch(LocalDaemon::default(), target, server, &url)
        .await
        .unwrap();
    assert_eq!(result.status, 307);
    assert_eq!(result.content_type, "text/plain");
    assert_eq!(result.location.as_deref(), Some("/second"));
    assert_eq!(result.bytes, vec![b'x'; 230_000]);
    page.await.unwrap();
    eprintln!("workspace preview kept server binding and received a 230 KB page through the host");
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn oversized_and_incomplete_responses_are_rejected() {
        for reply in [
            "HTTP/1.1 200 OK\r\nContent-Length: 2097153\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nabcd",
            "HTTP/1.1 200 OK\r\nContent-Length: 1\r\nContent-Encoding: gzip\r\n\r\nx",
        ] {
            let (origin, socket) = io::duplex(4096);
            tokio::spawn(async move {
                let mut origin = origin;
                let mut request = [0; 4096];
                let _ = origin.read(&mut request).await.unwrap();
                origin.write_all(reply.as_bytes()).await.unwrap();
            });
            assert!(
                exchange(socket, &Url::parse("http://dev.localhost/").unwrap())
                    .await
                    .is_err()
            );
        }
    }
}
