//! Finder and desktop launchers often set a system-only PATH. Ask the user's
//! login shell for its search path before launching our own daemon. Never
//! change the process environment or import arbitrary shell output.
use std::{
    env,
    ffi::{OsStr, OsString},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{io::AsyncReadExt, process::Command, time::timeout};

const LIMIT: u64 = 256 * 1024;

pub(super) async fn for_daemon() -> Option<OsString> {
    let inherited = env::var_os("PATH").unwrap_or_default();
    let mode = env::var("AIT_GPUI_LOGIN_PATH").unwrap_or_default();
    if mode == "0" || (mode != "1" && !system_only(&inherited)) {
        return None;
    }
    let home = env::home_dir().filter(|path| path.is_absolute())?;
    let shell = env::var_os("SHELL").map(PathBuf::from).unwrap_or_default();
    let login = timeout(Duration::from_secs(4), login_path(&shell, &home))
        .await
        .ok()
        .flatten();
    combined(login.as_deref(), &inherited, &home)
}

fn system_only(path: &OsStr) -> bool {
    env::split_paths(path).all(|dir| {
        matches!(
            dir.to_str(),
            Some(
                "" | "/bin"
                    | "/sbin"
                    | "/usr/bin"
                    | "/usr/sbin"
                    | "/usr/local/bin"
                    | "/usr/local/sbin"
            )
        )
    })
}

fn combined(login: Option<&OsStr>, inherited: &OsStr, home: &Path) -> Option<OsString> {
    let mut dirs = Vec::new();
    for dir in login
        .into_iter()
        .flat_map(env::split_paths)
        .chain(env::split_paths(inherited))
        .chain(
            [
                home.join(".local/bin"),
                home.join(".cargo/bin"),
                home.join(".bun/bin"),
                home.join(".npm-global/bin"),
                home.join(".volta/bin"),
                PathBuf::from("/opt/homebrew/bin"),
                PathBuf::from("/usr/local/bin"),
                PathBuf::from("/usr/bin"),
                PathBuf::from("/bin"),
            ]
            .into_iter()
            .filter(|dir| dir.is_dir()),
        )
    {
        if dir.is_absolute() && !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    env::join_paths(dirs).ok()
}

async fn login_path(shell: &Path, home: &Path) -> Option<OsString> {
    if !shell.is_absolute()
        || !matches!(
            shell.file_name()?.to_str()?,
            "bash" | "zsh" | "fish" | "ksh"
        )
    {
        return None;
    }
    let mut child = Command::new(shell)
        .args([
            "-i",
            "-l",
            "-c",
            r#"/usr/bin/printf '\0ait-path\0'; /usr/bin/printenv PATH; /usr/bin/printf '\0'"#,
        ])
        .current_dir(home)
        .env("HISTFILE", "/dev/null")
        .env_remove("AIT_SERVER_TOKEN")
        .env_remove("AIT_GPUI_URL")
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    let mut output = Vec::new();
    child
        .stdout
        .take()?
        .take(LIMIT)
        .read_to_end(&mut output)
        .await
        .ok()?;
    if output.len() as u64 >= LIMIT || !child.wait().await.ok()?.success() {
        return None;
    }
    parse_path(&output)
}

fn parse_path(bytes: &[u8]) -> Option<OsString> {
    let mut parts = bytes.split(|&b| b == 0);
    parts.find(|&part| part == b"ait-path")?;
    let path = parts.next()?.strip_suffix(b"\n")?;
    if path.is_empty() || path.contains(&b'\n') || parts.next().is_none() {
        return None;
    }
    Some(OsStr::from_bytes(path).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_terminal_launch_keeps_its_custom_path_and_shell_noise_is_ignored() {
        assert!(system_only(OsStr::new("/bin:/usr/bin:/usr/sbin")));
        assert!(!system_only(OsStr::new("/home/me/versions/bin:/bin")));
        assert_eq!(
            parse_path(b"noise\0ait-path\0/my tools:/usr/bin\n\0more").unwrap(),
            "/my tools:/usr/bin"
        );
        assert!(parse_path(b"\0ait-path\0/bin\nsecret\n\0").is_none());
        assert!(parse_path(b"nothing framed").is_none());
        let search = combined(
            Some(OsStr::new(":/my tools:/bin:.")),
            OsStr::new("/bin:/usr/bin"),
            Path::new("/home/test"),
        )
        .unwrap();
        let dirs = env::split_paths(&search).collect::<Vec<_>>();
        assert_eq!(
            &dirs[..3],
            &[
                Path::new("/my tools"),
                Path::new("/bin"),
                Path::new("/usr/bin")
            ]
        );
        assert!(dirs.iter().all(|d| d.is_absolute()));
    }

    #[tokio::test]
    async fn reads_only_the_selected_shells_path_from_a_disposable_home() {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().unwrap();
        let shell = home.path().join("zsh");
        std::fs::write(
            &shell,
            r#"#!/bin/sh
echo 'startup output'
PATH='/tmp/installed tools:/bin' /bin/sh -c "$4"
"#,
        )
        .unwrap();
        std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(
            login_path(&shell, home.path()).await.unwrap(),
            "/tmp/installed tools:/bin"
        );
    }
}
