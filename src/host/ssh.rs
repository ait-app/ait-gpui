//! OpenSSH carries the WebSocket over stdio. There is no local listening
//! port, remote shell command, password prompt or Ait token on the command line.
use anyhow::{Context, Result, ensure};
use std::process::Stdio;
use tokio::{
    io::{Join, join},
    process::{Child, ChildStdin, ChildStdout, Command},
};
use url::Url;

pub type Pipe = Join<ChildStdout, ChildStdin>;

#[derive(Clone)]
pub struct Route {
    pub uri: String,
    destination: String,
    port: Option<u16>,
    pub daemon_port: u16,
}
impl Route {
    pub fn parse(input: &str) -> Result<Self> {
        ensure!(
            !input.contains(['\0', '\t', '\r', '\n', ' ']),
            "Invalid character in SSH address."
        );
        let url = Url::parse(input).context("Use ssh://user@host:22?daemonPort=7316")?;
        ensure!(
            url.scheme() == "ssh"
                && url.password().is_none()
                && url.fragment().is_none()
                && matches!(url.path(), "" | "/")
                && url.port() != Some(0),
            "Use an SSH host, optional username and port, without a password or path."
        );
        let host = url
            .host_str()
            .context("Enter your SSH host.")?
            .trim_start_matches('[')
            .trim_end_matches(']');
        let user = url.username();
        let valid = |s: &str| {
            !s.starts_with('-')
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        };
        ensure!(
            !host.is_empty()
                && (valid(host) || host.parse::<std::net::Ipv6Addr>().is_ok())
                && valid(user),
            "Invalid SSH username or host. You can use a name from your SSH configuration."
        );
        let mut daemon_port = None;
        for (name, port) in url.query_pairs() {
            ensure!(
                name == "daemonPort" && daemon_port.is_none(),
                "Only daemonPort is supported for an SSH connection."
            );
            daemon_port = Some(
                port.parse::<u16>()
                    .ok()
                    .filter(|p| *p != 0)
                    .context("Specify a daemon port between 1 and 65535.")?,
            );
        }
        let destination = if user.is_empty() {
            host.into()
        } else {
            format!("{user}@{host}")
        };
        Ok(Self {
            uri: url.to_string(),
            destination,
            port: url.port(),
            daemon_port: daemon_port.unwrap_or(7316),
        })
    }
    pub fn label(&self) -> String {
        format!("SSH · {}", self.destination)
    }
    fn args(&self) -> Vec<String> {
        let mut args = vec!["-T".to_string()];
        for option in [
            "BatchMode=yes",
            "StrictHostKeyChecking=yes",
            "ConnectTimeout=8",
            "ForwardAgent=no",
            "PermitLocalCommand=no",
            "ClearAllForwardings=yes",
            "ControlPath=none",
        ] {
            args.extend(["-o".into(), option.into()]);
        }
        if let Some(port) = self.port {
            args.extend(["-p".into(), port.to_string()]);
        }
        args.extend([
            "-W".into(),
            format!("127.0.0.1:{}", self.daemon_port),
            "--".into(),
            self.destination.clone(),
        ]);
        args
    }
    pub fn connect(&self) -> Result<(Child, Pipe)> {
        let program = if cfg!(target_os = "macos") {
            "/usr/bin/ssh"
        } else {
            "ssh"
        };
        let mut command = Command::new(program);
        #[cfg(target_os = "linux")]
        crate::graphics::restore_for_child(&mut command);
        let mut child = command
            .args(self.args())
            .env_remove("AIT_SERVER_TOKEN")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .context("Could not start OpenSSH.")?;
        let pipe = join(
            child.stdout.take().context("Missing SSH output")?,
            child.stdin.take().context("Missing SSH input")?,
        );
        Ok((child, pipe))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn host_and_daemon_ports_are_independent() {
        let route = Route::parse("ssh://user@work:2222?daemonPort=7931").unwrap();
        assert_eq!(route.destination, "user@work");
        assert_eq!(route.port, Some(2222));
        let options = route.args();
        assert_eq!(
            &options[options.len() - 6..],
            ["-p", "2222", "-W", "127.0.0.1:7931", "--", "user@work"]
        );
        let default = Route::parse("ssh://lab").unwrap();
        assert!(default.port.is_none());
        assert_eq!(default.daemon_port, 7316);
        assert_eq!(
            Route::parse("ssh://user@[::1]:22").unwrap().destination,
            "user@::1"
        );
    }
    #[test]
    fn rejects_passwords_paths_and_option_like_hosts() {
        for bad in [
            "ssh://user:secret@host",
            "ssh://-V",
            "ssh://host/command",
            "ssh://host?port=1",
            "ssh://host?daemonPort=3&daemonPort=5",
            "ssh://host?daemonPort=0",
            "ssh://u%0a@host",
            "ssh://user@-host",
            "ssh://host:0",
        ] {
            assert!(Route::parse(bad).is_err(), "{bad}");
        }
    }
}
