//! Ait native browser sign-in. Only the owning task ever receives the access token.
use super::{FEATURES, valid_id};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::{Client, Method, redirect::Policy};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};
use url::Url;

pub const DEFAULT_CENTER: &str = "https://aitapp.cn/api";
pub const GLOBAL_CENTER: &str = "https://hub.ait-app.com/api";

pub fn normalize(value: &str) -> Result<String> {
    let center = if value.trim().is_empty() {
        DEFAULT_CENTER
    } else {
        value.trim()
    };
    let url = Url::parse(center).context("Enter an account service URL with https://")?;
    let loopback = matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"));
    ensure!(
        url.has_host()
            && (url.scheme() == "https" || (url.scheme() == "http" && loopback))
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "Use HTTPS without credentials or query parameters. HTTP is supported only on loopback."
    );
    let normalized = url.as_str().trim_end_matches('/');
    Ok(match normalized {
        "https://dash.ait-app.com:8443/api" | "https://aitapp.cn:8443/api" => DEFAULT_CENTER,
        _ => normalized,
    }
    .to_owned())
}

fn secret() -> Result<String> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| anyhow::anyhow!("Random generator unavailable"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

enum Callback {
    Code(String),
    Denied,
}

fn callback(path: &str, state: &str) -> Option<Callback> {
    if !path.starts_with("/auth/callback?") || path.contains('#') {
        return None;
    }
    let url = Url::parse(&format!("http://127.0.0.1{path}")).ok()?;
    let fields = |key: &str| {
        url.query_pairs()
            .filter(|(k, _)| k == key)
            .map(|(_, v)| v.into_owned())
            .collect::<Vec<String>>()
    };
    if fields("state").as_slice() != [state] {
        return None;
    }
    match (fields("code").as_slice(), fields("error").as_slice()) {
        ([code], []) if code.len() == 64 && code.bytes().all(|b| b.is_ascii_hexdigit()) => {
            Some(Callback::Code(code.clone()))
        }
        ([], [error])
            if (1..=80).contains(&error.len())
                && error.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') =>
        {
            Some(Callback::Denied)
        }
        _ => None,
    }
}

async fn handle(mut socket: TcpStream, host: &str, state: &str) -> Result<Option<Callback>> {
    let mut bytes = [0u8; 8192];
    let mut count = 0;
    while count < bytes.len() {
        let n = socket.read(&mut bytes[count..]).await?;
        if n == 0 {
            break;
        }
        count += n;
        if bytes[..count].windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
    }
    let req = std::str::from_utf8(&bytes[..count])?;
    let mut lines = req.lines();
    let mut first = lines.next().unwrap_or_default().split_ascii_whitespace();
    let hosts = lines
        .take_while(|s| !s.is_empty())
        .filter_map(|l| l.split_once(':'))
        .filter_map(|(k, v)| k.eq_ignore_ascii_case("host").then_some(v.trim()))
        .collect::<Vec<_>>();
    let answer = if req.contains("\r\n\r\n") && hosts == [host] && first.next() == Some("GET") {
        first.next().and_then(|path| callback(path, state))
    } else {
        None
    };
    let (status, text) = match &answer {
        Some(Callback::Code(_)) => (
            "200 OK",
            "Return to Ait GPUI to finish signing in. You can close this tab.",
        ),
        Some(Callback::Denied) => (
            "200 OK",
            "Sign-in was not completed. You can return to Ait GPUI.",
        ),
        None => (
            "400 Bad Request",
            "This callback is not valid for the current sign-in.",
        ),
    };
    let response = format!(
        "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'\r\n\r\n{text}",
        text.len()
    );
    let _ = socket.write_all(response.as_bytes()).await;
    Ok(answer)
}

async fn receive_code(listener: TcpListener, state: String) -> Result<String> {
    let host = listener.local_addr()?.to_string();
    loop {
        let (socket, _) = listener.accept().await?;
        if let Ok(Ok(Some(answer))) =
            timeout(Duration::from_secs(3), handle(socket, &host, &state)).await
        {
            return match answer {
                Callback::Code(code) => Ok(code),
                Callback::Denied => bail!("Sign-in was declined or expired. Start sign-in again."),
            };
        }
    }
}

pub(super) async fn request(
    client: &Client,
    url: String,
    token: Option<&str>,
    method: Method,
    data: Option<Value>,
) -> Result<Value> {
    let mut request = client
        .request(method, url)
        .header("Content-Type", "application/json");
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    if let Some(data) = data {
        request = request.json(&data);
    }
    let mut response = request
        .send()
        .await
        .map_err(|_| anyhow::anyhow!("Cannot reach the account service."))?;
    let status = response.status().as_u16();
    match status {
        204 => return Ok(Value::Null),
        401 | 403 => bail!("Account authorization failed. Sign in again."),
        200..=299 => {}
        _ => bail!("The account service returned HTTP {status}."),
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            bytes.len() + chunk.len() <= 1_048_576,
            "Account response exceeds 1 MiB"
        );
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).context("Invalid account response")
}

#[derive(Clone)]
pub(super) struct Access {
    pub center: String,
    pub display_name: String,
    pub expires: Instant,
    pub(super) client: Client,
    token: String,
    installation: String,
    registration: String,
    node_session: String,
    pub node: String,
    grant: Option<String>,
}
impl Access {
    pub async fn login(
        center: String,
        installation: String,
        browser: async_channel::Sender<String>,
    ) -> Result<Self> {
        let client = Client::builder()
            .redirect(Policy::none())
            .timeout(Duration::from_secs(12))
            .build()?;
        let methods = request(
            &client,
            format!("{center}/v1/auth/providers"),
            None,
            Method::GET,
            None,
        )
        .await?;
        ensure!(
            methods["authing_enabled"] == true && methods["native_login_enabled"] == true,
            "This service does not support browser sign-in from a desktop client."
        );
        let state = secret()?;
        let verifier = secret()?;
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let redirect = format!("http://{}/auth/callback", listener.local_addr()?);
        let mut authorize = Url::parse(&format!("{center}/v1/auth/authorize"))?;
        authorize
            .query_pairs_mut()
            .append_pair("redirect_uri", &redirect)
            .append_pair("state", &state)
            .append_pair("code_challenge", &challenge);
        browser
            .send(authorize.to_string())
            .await
            .map_err(|_| anyhow::anyhow!("Sign-in cancelled."))?;
        drop(browser);
        let code = timeout(Duration::from_secs(600), receive_code(listener, state))
            .await
            .context("Browser sign-in expired.")??;
        let data = request(
            &client,
            format!("{center}/v1/auth/client/exchange"),
            None,
            Method::POST,
            Some(json!({"code":code,"code_verifier":verifier})),
        )
        .await?;
        let token = data["access_token"]
            .as_str()
            .filter(|t| {
                !t.is_empty() && t.len() <= 16384 && t.bytes().all(|b| b.is_ascii_graphic())
            })
            .context("Invalid account access grant")?;
        let seconds = data["expires_in"]
            .as_u64()
            .filter(|s| *s > 0)
            .context("Invalid account lifetime")?;
        let expires = Instant::now()
            .checked_add(Duration::from_secs(seconds))
            .context("Invalid account lifetime")?;
        let display_name = ["display_name", "email", "phone_number"]
            .iter()
            .find_map(|key| {
                data["user"][key]
                    .as_str()
                    .map(str::trim)
                    .filter(|n| !n.is_empty())
            })
            .context("Missing account identity")?
            .to_owned();
        Ok(Self {
            center,
            installation,
            display_name,
            expires,
            token: token.to_owned(),
            client,
            registration: uuid::Uuid::new_v4().to_string(),
            node_session: String::new(),
            node: String::new(),
            grant: None,
        })
    }
    pub(super) async fn api(
        &self,
        path: &str,
        method: Method,
        body: Option<Value>,
    ) -> Result<Value> {
        ensure!(
            self.expires > Instant::now(),
            "Account session expired. Sign in again."
        );
        request(
            &self.client,
            format!("{}{}", self.center, path),
            Some(&self.token),
            method,
            body,
        )
        .await
    }
    async fn register(&mut self) -> Result<()> {
        let platform = if cfg!(target_os = "macos") {
            "darwin"
        } else if cfg!(windows) {
            "win32"
        } else {
            std::env::consts::OS
        };
        let registered=self.api("/v1/nodes/register",Method::POST,Some(json!({
            "registration_id":self.registration, "installation_id":self.installation,
            "display_name":"Ait GPUI","platform":platform,"app_version":env!("CARGO_PKG_VERSION"),"runtime":null,
        }))).await?;
        self.node = valid_id(&registered["node_id"])?;
        self.node_session = valid_id(&registered["node_session_id"])?;
        if registered["hub_ep"] == "access" && registered["hub_ticket"].is_string() {
            self.grant = Some(ticket(&registered, true)?);
        }
        Ok(())
    }
    pub async fn ticket(&mut self) -> Result<String> {
        if self.node_session.is_empty() {
            self.register().await?;
        }
        if let Some(ticket) = self.grant.take() {
            return Ok(ticket);
        }
        let url = format!("/v1/node-sessions/{}/hub-tickets", self.node_session);
        match self
            .api(&url, Method::POST, Some(json!({"ep":"access"})))
            .await
        {
            Ok(grant) => ticket(&grant, false),
            Err(error) => {
                self.node_session.clear();
                self.registration = uuid::Uuid::new_v4().to_string();
                Err(error)
            }
        }
    }
    pub async fn logout(&self) {
        if !self.node_session.is_empty() {
            let path = format!("/v1/node-sessions/{}", self.node_session);
            let _ = self.api(&path, Method::DELETE, None).await;
        }
    }
}

fn ticket(grant: &Value, on_register: bool) -> Result<String> {
    ensure!(
        grant["hub_path"] == "/v1/hub" && (on_register || grant["protocol"] == "ait-hub-v1"),
        "Unsupported Ait Hub protocol."
    );
    let features = grant["hub_features"]
        .as_array()
        .context("Missing Hub capability list")?;
    ensure!(
        FEATURES
            .iter()
            .chain(std::iter::once(&"bulk"))
            .all(|f| features.iter().any(|v| v == *f)),
        "The account service is missing required Ait Hub features."
    );
    Ok(grant["hub_ticket"]
        .as_str()
        .filter(|t| t.len() == 64 && t.bytes().all(|c| c.is_ascii_hexdigit()))
        .context("Malformed Ait Hub ticket")?
        .to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn service_canonicalization() {
        assert_eq!(
            normalize("https://host.invalid/api/").unwrap(),
            "https://host.invalid/api"
        );
        assert!(normalize("http://localhost:8080/api").is_ok());
        for invalid in [
            "http://10.0.0.1/",
            "https://user:pass@host",
            "file:///tmp",
            "https://host/?token=bad",
        ] {
            assert!(normalize(invalid).is_err());
        }
    }
    #[test]
    fn callback_matches_one_sign_in() {
        let path = format!("/auth/callback?code={}&state=expected", "a".repeat(64));
        assert!(matches!(
            callback(&path, "expected"),
            Some(Callback::Code(_))
        ));
        assert!(matches!(
            callback("/auth/callback?state=expected&error=declined", "expected"),
            Some(Callback::Denied)
        ));
        for bad in [
            path.replace("expected", "wrong"),
            format!("{path}&state=expected"),
            format!("{path}&error=expired"),
            path.replace("callback", "other"),
            format!("{path}#fragment"),
        ] {
            assert!(callback(&bad, "expected").is_none());
        }
    }
}
