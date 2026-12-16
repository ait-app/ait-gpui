use super::{
    Endpoint, Target, daemon_path, data_dir, discover, local_address, ready_address, token,
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    env, fs,
    net::SocketAddr,
    path::Path,
    process::Stdio,
    sync::{Arc, RwLock},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncSeekExt, BufReader},
    process::{Child, Command},
    sync::Mutex,
    time::{sleep, timeout},
};

pub(super) fn alive(pid: u32) -> bool {
    let Ok(pid) = i32::try_from(pid) else {
        return false;
    };
    #[cfg(unix)]
    {
        pid > 1 && nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None).is_ok()
    }
    #[cfg(not(unix))]
    {
        pid > 1
    }
}

/// A saved LAN interface is trusted only when it exactly matches the
/// user's requested bind address. Never trust a remote address from a log.
pub(super) fn connect_address(address: SocketAddr, configured: SocketAddr) -> Result<String> {
    if !address.ip().is_unspecified() && address.ip() == configured.ip() && address.port() > 0 {
        if !address.ip().is_loopback() {
            ensure_local_ip(address.ip())?;
        }
        Ok(address.to_string())
    } else {
        local_address(address)
    }
}

/// A previously configured interface could belong to another machine after
/// moving networks. Validate it on this host before using the private token.
pub fn ensure_local_ip(ip: std::net::IpAddr) -> Result<()> {
    ensure!(!ip.is_multicast(), "Choose a local unicast address.");
    if !ip.is_loopback() && !ip.is_unspecified() {
        std::net::UdpSocket::bind(SocketAddr::new(ip, 0))
            .context("This computer does not have the selected IP address.")?;
    }
    Ok(())
}

struct Owned {
    child: Child,
    retained: bool,
}
impl Drop for Owned {
    fn drop(&mut self) {
        // Cover cancellation while starting a process, including early
        // failure between spawning and the first authenticated connection.
        if !self.retained {
            let _ = self.child.start_kill();
        }
    }
}
#[derive(Clone, Default)]
pub struct LocalDaemon {
    process: Arc<Mutex<Option<(Owned, Endpoint)>>>,
    listen: Arc<RwLock<Option<SocketAddr>>>,
}

impl LocalDaemon {
    pub fn configure(&self, address: SocketAddr) {
        *self.listen.write().expect("daemon listen settings") = Some(address);
    }
    pub fn address(&self) -> Result<SocketAddr> {
        if let Ok(value) = env::var("AIT_SERVER_LISTEN") {
            return value.parse().context("Invalid AIT_SERVER_LISTEN");
        }
        Ok(self
            .listen
            .read()
            .expect("daemon listen settings")
            .unwrap_or_else(|| SocketAddr::from(([127, 0, 0, 1], 0))))
    }
    pub fn owned_pid(&self) -> Option<u32> {
        self.process.try_lock().ok()?.as_ref()?.0.child.id()
    }

    pub fn owned_endpoint(&self) -> Option<(u32, Endpoint)> {
        let owned = self.process.try_lock().ok()?;
        let (process, endpoint) = owned.as_ref()?;
        Some((process.child.id()?, endpoint.clone()))
    }

    pub async fn endpoint(&self, target: &Target) -> Result<Endpoint> {
        match target {
            Target::Direct(endpoint) => return Ok(endpoint.clone()),
            Target::Online(_) => bail!("An online host requires a Hub link."),
            Target::InvalidConfiguration(reason) => bail!("{reason}"),
            Target::Local => {}
        }
        let mut owned = self.process.lock().await;
        if let Some((process, endpoint)) = owned.as_mut() {
            if process.child.try_wait()?.is_none() {
                return Ok(endpoint.clone());
            }
            *owned = None;
        }
        let dir = data_dir()?;
        let lookup = dir.clone();
        let listen = self.address()?;
        if let Some(endpoint) =
            tokio::task::spawn_blocking(move || discover(&lookup, listen)).await??
        {
            return Ok(endpoint);
        }
        let (process, endpoint) = launch(&dir, listen).await?;
        *owned = Some((process, endpoint.clone()));
        Ok(endpoint)
    }

    /// Release only a process created by this instance. Daemons discovered
    /// through logs, a handover or a URL never enter this slot.
    pub async fn finish(&self, keep: bool) {
        let mut owned = self.process.lock().await;
        if let Some((mut process, _)) = owned.take() {
            if keep {
                process.retained = true;
            } else {
                terminate(&mut process).await;
            }
        }
    }
    pub async fn shutdown(&self) {
        self.finish(false).await;
    }

    pub async fn stop_for_restart(&self, pid: u32) -> Result<()> {
        let mut owned = self.process.lock().await;
        ensure!(
            owned.as_ref().and_then(|(p, _)| p.child.id()) == Some(pid),
            "The local daemon has changed. Reopen settings."
        );
        if let Some((mut process, _)) = owned.take() {
            terminate(&mut process).await;
        }
        Ok(())
    }
}

async fn terminate(process: &mut Owned) {
    let child = &mut process.child;
    #[cfg(unix)]
    if let Some(id) = child.id() {
        use nix::{
            sys::signal::{Signal, kill},
            unistd::Pid,
        };
        let _ = kill(Pid::from_raw(id as i32), Signal::SIGTERM);
    }
    if timeout(Duration::from_secs(6), child.wait()).await.is_err() {
        let _ = child.kill().await;
    }
}

async fn launch(dir: &Path, listen: SocketAddr) -> Result<(Owned, Endpoint)> {
    ensure_local_ip(listen.ip())?;
    let mut directory = fs::DirBuilder::new();
    let mut options = fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        directory.mode(0o700);
        options.mode(0o600).custom_flags(nix::libc::O_NOFOLLOW);
    }
    directory.recursive(true).create(dir)?;
    let path = dir.join("daemon.log");
    if fs::metadata(&path).is_ok_and(|info| info.len() > 10 * 1024 * 1024) {
        let _ = fs::rename(&path, dir.join("daemon.log.1"));
    }
    let log = options
        .create(true)
        .append(true)
        .open(&path)
        .context("Cannot open the daemon log")?;
    let offset = log.metadata()?.len();
    let mut source = tokio::fs::File::open(&path).await?;
    source.seek(std::io::SeekFrom::Start(offset)).await?;
    let mut command = Command::new(daemon_path());
    command
        .arg("--data-dir")
        .arg(dir)
        .arg("--listen")
        .arg(listen.to_string())
        .args(["--log-level", "info"])
        .env_remove("AIT_SERVER_LISTEN")
        .env_remove("AITD_BIN")
        .env(
            "AIT_SERVER_HUB_NOTIFICATIONS",
            env::var("AIT_SERVER_HUB_NOTIFICATIONS").unwrap_or_else(|_| "true".into()),
        )
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log);
    #[cfg(unix)]
    {
        command.process_group(0);
        if let Some(path) = super::path::for_daemon().await {
            command.env("PATH", path);
        }
    }
    #[cfg(target_os = "linux")]
    crate::graphics::restore_for_child(&mut command);
    let child = match command.spawn() {
        Ok(child) => child,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => bail!(super::NO_DAEMON),
        Err(e) => return Err(e).context("Cannot start the Ait daemon"),
    };
    let mut process = Owned {
        child,
        retained: false,
    };
    let address = timeout(Duration::from_secs(25), async {
        let mut input = BufReader::new(source);
        let mut line = String::new();
        loop {
            if process.child.try_wait()?.is_some() {
                bail!("aitd stopped during startup. Check your listen address and Ait daemon log.");
            }
            if input.read_line(&mut line).await? == 0 {
                sleep(Duration::from_millis(60)).await;
                continue;
            }
            if line.ends_with('\n') {
                if let Some(address) = ready_address(&line) {
                    ensure!(
                        address.ip() == listen.ip()
                            && (listen.port() == 0 || address.port() == listen.port()),
                        "Unexpected Ait listener"
                    );
                    return connect_address(address, listen);
                }
                line.clear();
            }
        }
    })
    .await
    .context("Timed out starting aitd")??;
    let endpoint = Endpoint::direct(&address, &token(dir)?)?;
    Ok((process, endpoint))
}
