//! Connection choices and ownership of an optional local daemon. No Electron state is written.
#[cfg(unix)]
mod path;
mod process;
mod saved;
pub use saved::SavedHost;
mod ssh;
pub use process::{LocalDaemon, ensure_local_ip};
use std::{
    env,
    fs::{self, File, TryLockError},
    io::{Read, Seek, SeekFrom},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use url::Url;

#[derive(Clone)]
pub enum Target {
    Local,
    Direct(Endpoint),
    Online(crate::online::Remote),
    InvalidConfiguration(String),
}

impl Target {
    /// Resolve the environment override before choosing any local capabilities.
    /// An explicitly configured host uses the same route as the connection form.
    pub fn startup() -> Self {
        let Some(url) = env::var_os("AIT_GPUI_URL") else {
            return Self::Local;
        };
        Self::configured(url.to_str(), env::var("AIT_SERVER_TOKEN").ok().as_deref())
    }

    fn configured(url: Option<&str>, token: Option<&str>) -> Self {
        let Some(url) = url else {
            return Self::InvalidConfiguration("AIT_GPUI_URL must be UTF-8.".into());
        };
        let Some(token) = token else {
            return Self::InvalidConfiguration("Set AIT_SERVER_TOKEN for AIT_GPUI_URL.".into());
        };
        match Endpoint::direct(url, token) {
            Ok(endpoint) => Self::Direct(endpoint),
            Err(error) => Self::InvalidConfiguration(error.to_string()),
        }
    }
}

/// Deliberately has neither a Debug nor a Serialize implementation.
#[derive(Clone)]
pub struct Endpoint {
    pub url: Url,
    pub token: String,
    pub tunnel: Option<ssh::Route>,
    expected_server: Option<String>,
}

impl Endpoint {
    pub fn direct(address: &str, token: &str) -> Result<Self> {
        let tunnel = address
            .trim()
            .starts_with("ssh://")
            .then(|| ssh::Route::parse(address.trim()))
            .transpose()?;
        let url = match &tunnel {
            Some(route) => normalize(&format!("127.0.0.1:{}", route.daemon_port))?,
            None => normalize(address)?,
        };
        let token = token.trim();
        ensure!(
            (32..=256).contains(&token.len()) && token.bytes().all(|c| c.is_ascii_graphic()),
            "Enter the Ait API token (32–256 visible ASCII characters)."
        );
        Ok(Self {
            url,
            token: token.into(),
            tunnel,
            expected_server: None,
        })
    }

    pub fn verify_server(&self, received: &str) -> Result<()> {
        ensure!(
            self.expected_server
                .as_deref()
                .is_none_or(|id| id == received),
            "This address returned a different Ait host. Check your saved connection."
        );
        Ok(())
    }

    pub fn uri(&self) -> &str {
        self.tunnel
            .as_ref()
            .map_or(self.url.as_str(), |route| route.uri.as_str())
    }

    pub fn cleartext_remote(&self) -> bool {
        self.tunnel.is_none()
            && self.url.scheme() == "ws"
            && !matches!(
                self.url.host_str(),
                Some("localhost" | "127.0.0.1" | "[::1]")
            )
    }

    pub fn address(&self) -> String {
        if let Some(route) = &self.tunnel {
            return route.label();
        }
        self.url[url::Position::BeforeHost..url::Position::AfterPort].into()
    }
}

fn normalize(address: &str) -> Result<Url> {
    let address = address.trim();
    let mut url = if address.contains("://") {
        Url::parse(address)
    } else {
        Url::parse(&format!("ws://{address}"))
    }
    .context("Use a host and port or a WebSocket URL")?;
    let scheme = match url.scheme() {
        "http" | "ws" => "ws",
        "https" | "wss" => "wss",
        _ => bail!("Use ws:// or wss:// for a direct Ait connection."),
    };
    ensure!(
        url.has_host()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "Keep credentials and parameters out of the host address."
    );
    let explicit_default_port = address.contains("://");
    url.set_scheme(scheme)
        .map_err(|_| anyhow::anyhow!("Invalid server address"))?;
    if !explicit_default_port && url.port().is_none() {
        url.set_port(Some(7316))
            .map_err(|_| anyhow::anyhow!("Invalid host port"))?;
    }
    ensure!(
        url.port() != Some(0),
        "The host must have a listening port."
    );
    if url.path() == "/" {
        url.set_path("/v1/ws");
    }
    Ok(url)
}

pub fn data_dir() -> Result<PathBuf> {
    if let Some(path) = env::var_os("AIT_SERVER_DATA_DIR").filter(|p| !p.is_empty()) {
        return Ok(PathBuf::from(path));
    }
    let home = env::home_dir().context("Cannot locate your home directory")?;
    Ok([".ait", ".ait-server-desktop", ".ait-server"]
        .iter()
        .map(|name| home.join(name))
        .find(|dir| dir.is_dir())
        .unwrap_or_else(|| home.join(".ait")))
}

fn local_address(mut address: SocketAddr) -> Result<String> {
    ensure!(address.port() > 0, "Waiting for a local Ait listener.");
    if address.ip().is_unspecified() {
        address.set_ip(if address.is_ipv4() {
            IpAddr::V4(Ipv4Addr::LOCALHOST)
        } else {
            IpAddr::V6(Ipv6Addr::LOCALHOST)
        });
    }
    // Discovery must never forward the private API token to a remote address.
    ensure!(
        address.ip().is_loopback(),
        "For a LAN host, enter the address and token in Connect to host."
    );
    Ok(address.to_string())
}

fn ready_address(line: &str) -> Option<SocketAddr> {
    line.split_once("daemon ready")?
        .1
        .trim_start()
        .strip_prefix("listen=")?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

fn log_address(dir: &Path) -> Option<SocketAddr> {
    for name in ["daemon.log", "daemon.log.1"] {
        let Ok(mut file) = File::open(dir.join(name)) else {
            continue;
        };
        let len = file.metadata().ok()?.len();
        // Search backwards in blocks. The current daemon may have been up for days.
        let mut end = len;
        while end > 0 {
            let start = end.saturating_sub(64 * 1024);
            file.seek(SeekFrom::Start(start)).ok()?;
            let mut bytes = Vec::new();
            (&mut file)
                .take(end - start + 160)
                .read_to_end(&mut bytes)
                .ok()?;
            if let Some(address) = String::from_utf8_lossy(&bytes)
                .lines()
                .rev()
                .find_map(ready_address)
            {
                return Some(address);
            }
            end = start;
        }
    }
    None
}

fn in_use(dir: &Path) -> Result<bool> {
    let file = match File::open(dir.join("instance.lock")) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    match file.try_lock() {
        Ok(()) => Ok(false),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(error)) => Err(error.into()),
    }
}

pub const NO_DAEMON: &str =
    "Install aitd or set AITD_BIN to start a local host. You can also connect to another computer.";
pub const NO_TOKEN: &str =
    "Start a local Ait host or connect to a host with its address and token.";

fn token(dir: &Path) -> Result<String> {
    if let Ok(value) = env::var("AIT_SERVER_TOKEN") {
        return Ok(value);
    }
    match fs::read_to_string(dir.join("local-api.token")) {
        Ok(token) => Ok(token),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => bail!(NO_TOKEN),
        Err(e) => Err(e).context("Cannot read the local Ait API token"),
    }
}

#[derive(Deserialize)]
struct Retained {
    pid: u32,
    listen: SocketAddr,
    token: String,
}

fn discover(dir: &Path, preferred: SocketAddr) -> Result<Option<Endpoint>> {
    let locked = in_use(dir)?;
    if !locked && !cfg!(windows) && env::var_os("AIT_GPUI_NO_SPAWN").is_none() {
        return Ok(None);
    }
    if env::var_os("AIT_SERVER_LISTEN").is_some() && preferred.port() > 0 {
        return Endpoint::direct(
            &process::connect_address(preferred, preferred)?,
            &token(dir)?,
        )
        .map(Some);
    }
    if let Ok(bytes) = fs::read(dir.join("desktop-daemon.json"))
        && let Ok(record) = serde_json::from_slice::<Retained>(&bytes)
        && process::alive(record.pid)
    {
        return Endpoint::direct(&local_address(record.listen)?, &record.token).map(Some);
    }
    let address = log_address(dir).unwrap_or_else(|| {
        if preferred.port() != 0 {
            preferred
        } else {
            SocketAddr::from((Ipv4Addr::LOCALHOST, 7316))
        }
    });
    Endpoint::direct(&process::connect_address(address, preferred)?, &token(dir)?).map(Some)
}

fn daemon_path() -> PathBuf {
    if let Some(bin) = env::var_os("AITD_BIN") {
        return bin.into();
    }
    if let Ok(exe) = env::current_exe()
        && let Some(dir) = exe.parent()
    {
        for path in [
            dir.join("../Helpers/aitd"),
            dir.join("../Resources/bin/aitd"),
            dir.join("aitd"),
        ] {
            if path.is_file() {
                return path;
            }
        }
    }
    #[cfg(target_os = "macos")]
    for path in [
        PathBuf::from("/Applications/Ait.app/Contents/Resources/bin/aitd"),
        env::home_dir()
            .unwrap_or_default()
            .join("Applications/Ait.app/Contents/Resources/bin/aitd"),
    ] {
        if path.is_file() {
            return path;
        }
    }
    "aitd".into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configured_hosts_use_the_same_route_as_the_connection_form() {
        let token = "x".repeat(48);
        for (address, ssh, plaintext) in [
            ("ssh://me@studio:2222?daemonPort=8111", true, false),
            ("wss://studio.example/v1/ws", false, false),
            ("ws://studio.example:7316", false, true),
            ("127.0.0.1:7316", false, false),
            ("[::1]:7316", false, false),
        ] {
            let Target::Direct(endpoint) = Target::configured(Some(address), Some(&token)) else {
                panic!("configured host was not a direct endpoint");
            };
            assert_eq!(endpoint.tunnel.is_some(), ssh);
            assert_eq!(endpoint.cleartext_remote(), plaintext);
            assert_eq!(
                endpoint.uri(),
                Endpoint::direct(address, &token).unwrap().uri()
            );
        }
    }

    #[test]
    fn an_invalid_override_cannot_fall_back_to_a_local_daemon() {
        let token = "x".repeat(48);
        for target in [
            Target::configured(None, Some(&token)),
            Target::configured(Some("ssh://studio"), None),
            Target::configured(Some("ssh://studio?daemonPort=0"), Some(&token)),
            Target::configured(Some(""), Some(&token)),
            Target::configured(Some("localhost"), Some("short")),
        ] {
            let Target::InvalidConfiguration(reason) = target else {
                panic!("accepted invalid host settings");
            };
            assert!(!reason.contains(&token));
        }
    }

    #[test]
    fn normalize_addresses_without_credentials() {
        assert_eq!(
            normalize("localhost").unwrap().as_str(),
            "ws://localhost:7316/v1/ws"
        );
        assert_eq!(
            normalize("https://example.com/ait/v1/ws").unwrap().as_str(),
            "wss://example.com/ait/v1/ws"
        );
        assert_eq!(
            normalize("[::1]:8080").unwrap().as_str(),
            "ws://[::1]:8080/v1/ws"
        );
        for address in [
            "wss://user:key@server",
            "ws://host/?key=x",
            "ws://host/#secret",
            "file:///etc",
            "ws://host:0",
        ] {
            assert!(normalize(address).is_err());
        }
    }

    #[test]
    fn local_secrets_stay_local() {
        assert_eq!(
            local_address("[::]:8800".parse().unwrap()).unwrap(),
            "[::1]:8800"
        );
        assert!(local_address("192.0.2.1:8080".parse().unwrap()).is_err());
        assert!(ensure_local_ip("224.0.0.1".parse().unwrap()).is_err());
        let remote = "192.0.2.1:8080".parse().unwrap();
        assert!(process::connect_address(remote, remote).is_err());
        assert_eq!(
            process::connect_address("0.0.0.0:7316".parse().unwrap(), remote).unwrap(),
            "127.0.0.1:7316"
        );
    }

    #[test]
    fn desktop_log_finds_latest_listener_across_read_boundary() {
        let temp = tempfile::tempdir().unwrap();
        let lines = format!(
            "daemon ready listen=127.0.0.1:1\nINFO daemon ready listen=0.0.0.0:40101\n{}",
            "x".repeat(65525)
        );
        fs::write(temp.path().join("daemon.log"), lines).unwrap();
        assert_eq!(log_address(temp.path()).unwrap().port(), 40101);
    }
}
