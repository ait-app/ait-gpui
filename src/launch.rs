//! Desktop launch requests. Never send a folder selected in Finder or the
//! command line to a remote host, even if it is the configured default.
use anyhow::{Context, Result, bail, ensure};
use std::{ffi::OsString, path::Path};

pub fn local_folders() -> bool {
    !cfg!(windows) && std::env::var_os("AIT_GPUI_URL").is_none()
}

pub fn directory(input: &Path) -> Result<String> {
    let path = input
        .canonicalize()
        .with_context(|| format!("Cannot open {}", input.display()))?;
    ensure!(
        path.is_dir(),
        "Choose an existing folder, {}",
        input.display()
    );
    path.into_os_string()
        .into_string()
        .map_err(|_| anyhow::anyhow!("Ait project paths must be UTF-8."))
}

pub fn folder_url(raw: &str) -> Option<String> {
    let url = url::Url::parse(raw).ok()?;
    if url.scheme() != "file"
        || url.host_str().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    directory(&url.to_file_path().ok()?).ok()
}

/// Both identifiers are opaque. A link cannot supply a host address,
/// credentials, a prompt or any other action to take on the agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentLink {
    pub server: String,
    pub agent: String,
}
impl AgentLink {
    pub fn parse(input: &str) -> Option<Self> {
        let (scheme, path) = input.trim().split_once("://h/")?;
        if !matches!(scheme, "ait" | "ait-gpui")
            || path.contains(['?', '#', '\\'])
            || path.len() > 4096
        {
            return None;
        }
        let parts = path
            .split('/')
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>();
        let [host, "agent", agent] = parts.as_slice() else {
            return None;
        };
        fn identifier(s: &str) -> Option<String> {
            for escape in s.split('%').skip(1) {
                if !escape
                    .as_bytes()
                    .get(..2)?
                    .iter()
                    .all(u8::is_ascii_hexdigit)
                {
                    return None;
                }
            }
            let decoded = percent_encoding::percent_decode_str(s).decode_utf8().ok()?;
            let id = decoded.trim();
            (!id.is_empty()
                && id.len() <= 512
                && !matches!(id, "." | "..")
                && !decoded.chars().any(char::is_control))
            .then(|| id.to_owned())
        }
        Some(Self {
            server: identifier(host)?,
            agent: identifier(agent)?,
        })
    }
    pub fn url(&self) -> String {
        use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
        const ENCODE: &AsciiSet = &NON_ALPHANUMERIC
            .remove(b'-')
            .remove(b'_')
            .remove(b'.')
            .remove(b'~');
        format!(
            "ait-gpui://h/{}/agent/{}",
            utf8_percent_encode(&self.server, ENCODE),
            utf8_percent_encode(&self.agent, ENCODE)
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Destination {
    Usage,
    Project(String),
    Agent(AgentLink),
}
impl Destination {
    pub fn from_url(raw: &str, allow_folders: bool) -> Option<Self> {
        if matches!(
            raw,
            "ait://usage" | "ait://usage/" | "ait-gpui://usage" | "ait-gpui://usage/"
        ) {
            return Some(Self::Usage);
        }
        if let Some(link) = AgentLink::parse(raw) {
            return Some(Self::Agent(link));
        }
        allow_folders
            .then(|| folder_url(raw))
            .flatten()
            .map(Self::Project)
    }
}

#[derive(Default, Debug)]
pub struct Launch {
    pub check: bool,
    #[cfg(target_os = "linux")]
    pub opengl: bool,
    pub smoke: bool,
    #[cfg(all(unix, feature = "ui-smoke"))]
    pub native: bool,
    pub destinations: Vec<Destination>,
}

impl Launch {
    pub fn parse(
        input: impl IntoIterator<Item = OsString>,
        allow_folders: bool,
    ) -> Result<Option<Self>> {
        let mut launch = Self::default();
        let mut args = input.into_iter();
        let mut positional = false;
        while let Some(arg) = args.next() {
            let path = match arg.to_str().filter(|_| !positional) {
                Some("--version" | "-V") => {
                    println!("Ait GPUI {}", env!("CARGO_PKG_VERSION"));
                    return Ok(None);
                }
                Some("--help" | "-h") => {
                    println!(
                        concat!(
                            "Ait GPUI {}\n\nUsage: ait-gpui [--open-project] [FOLDER ...]\n",
                            "       ait-gpui ait-gpui://h/SERVER/agent/AGENT\n",
                            "       ait-gpui ait-gpui://usage\n",
                            "       ait-gpui --check\n\n",
                            "  --open-project FOLDER   Open a local project in its own window\n",
                            "  --check                 Validate the host directory and exit\n",
                            "  --version               Print the desktop version\n",
                            "  --help                  Show this help\n\n",
                            "Set AIT_GPUI_NO_SPAWN=1 to require an existing daemon."
                        ),
                        env!("CARGO_PKG_VERSION")
                    );
                    #[cfg(target_os = "linux")]
                    println!(
                        "  --opengl                Use OpenGL when the Vulkan window stays blank"
                    );
                    #[cfg(all(unix, feature = "ui-smoke"))]
                    println!(
                        "  --ui-smoke              Exercise GPUI with isolated data\n  --window-smoke          Verify native startup and shutdown"
                    );
                    return Ok(None);
                }
                #[cfg(target_os = "linux")]
                Some("--opengl") => {
                    launch.opengl = true;
                    continue;
                }
                Some("--check") => {
                    launch.check = true;
                    continue;
                }
                Some("--ui-smoke") => {
                    launch.smoke = true;
                    continue;
                }
                #[cfg(all(unix, feature = "ui-smoke"))]
                Some("--window-smoke") => {
                    launch.native = true;
                    continue;
                }
                Some(arg) if cfg!(target_os = "macos") && arg.starts_with("-psn_") => continue,
                Some("--") => {
                    positional = true;
                    continue;
                }
                Some("--open-project") => {
                    args.next().context("--open-project requires a folder.")?
                }
                Some(arg)
                    if arg.starts_with("ait://")
                        || arg.starts_with("ait-gpui://")
                        || arg.starts_with("file://") =>
                {
                    let destination = Destination::from_url(arg, allow_folders)
                        .context("Invalid Ait link or unavailable local folder.")?;
                    if !launch.destinations.contains(&destination) {
                        launch.destinations.push(destination);
                    }
                    continue;
                }
                Some(arg) if arg.starts_with('-') => {
                    bail!("Unknown argument. See ait-gpui --help.")
                }
                _ => arg,
            };
            ensure!(
                allow_folders,
                "Local folder arguments require a local Ait daemon. For a remote host, use Open by path inside Ait."
            );
            let destination = Destination::Project(directory(Path::new(&path))?);
            if !launch.destinations.contains(&destination) {
                launch.destinations.push(destination);
            }
        }
        ensure!(
            !launch.check || !launch.smoke,
            "Choose either --check or --ui-smoke."
        );
        ensure!(
            (!launch.check && !launch.smoke) || launch.destinations.is_empty(),
            "Checks cannot open project folders or conversations."
        );
        #[cfg(all(unix, feature = "ui-smoke"))]
        ensure!(
            !launch.native || (!launch.check && !launch.smoke),
            "Use --window-smoke on its own."
        );
        Ok(Some(launch))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_is_a_separate_exact_route() {
        for raw in [
            "ait://usage",
            "ait://usage/",
            "ait-gpui://usage",
            "ait-gpui://usage/",
        ] {
            assert_eq!(Destination::from_url(raw, false), Some(Destination::Usage));
        }
        for raw in [
            "ait://usage/export",
            "ait-gpui://usage?host=x",
            "ait-gpui://usage#share",
            "https://usage",
        ] {
            assert_eq!(Destination::from_url(raw, true), None);
        }
    }

    #[test]
    fn launch_opens_folders_once_and_never_during_checks() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("project with spaces");
        std::fs::create_dir(&path).unwrap();
        let arg = path.into_os_string();
        let parsed = Launch::parse(["--open-project".into(), arg.clone(), arg.clone()], true)
            .unwrap()
            .unwrap();
        assert_eq!(parsed.destinations.len(), 1);
        assert!(Launch::parse(["--check".into(), arg.clone()], true).is_err());
        assert!(Launch::parse([arg], false).is_err());
        assert!(Launch::parse(["--open-project".into()], true).is_err());
    }

    #[test]
    fn desktop_folder_uri_is_local_only_and_deduplicated() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project #1");
        std::fs::create_dir(&project).unwrap();
        let url = url::Url::from_directory_path(&project).unwrap();
        let raw = OsString::from(url.as_str());
        let parsed = Launch::parse([raw.clone(), project.into_os_string()], true)
            .unwrap()
            .unwrap();
        assert_eq!(parsed.destinations.len(), 1);
        assert!(Launch::parse([raw], false).is_err());
        assert!(Launch::parse(["file://server/path".into()], true).is_err());
        assert!(Launch::parse([format!("{url}?run=1").into()], true).is_err());
    }

    #[test]
    fn conversation_links_round_trip_opaque_ids_and_ignore_actions() {
        let link = AgentLink {
            server: "server ☕/one".into(),
            agent: "a-b_c?%2F#".into(),
        };
        let url = link.url();
        assert_eq!(
            url,
            "ait-gpui://h/server%20%E2%98%95%2Fone/agent/a-b_c%3F%252F%23"
        );
        assert_eq!(AgentLink::parse(&url), Some(link.clone()));
        let original = url.replacen("ait-gpui:", "ait:", 1);
        let args = Launch::parse([original.into(), url.clone().into()], false)
            .unwrap()
            .unwrap();
        assert_eq!(args.destinations, vec![Destination::Agent(link)]);
        assert!(Launch::parse(["--check".into(), url.into()], true).is_err());
        for bad in [
            "ait://user@h/id/agent/x",
            "ait://h:7316/id/agent/x",
            "https://h/id/agent/x",
            "ait://h/id/agent/x?command=run",
            "ait://h/id/agent/x#",
            "ait://h/id/agent/x/delete",
            "ait://h/id/agent/",
            "ait://h/%00/agent/x",
            "ait://h/../agent/x",
            "ait://h/a/agent/b%",
            "ait://h/id/agent/%FE",
            "ait-gpui://h/h/agent/%20",
            "ait://h/id/agent/a\\b",
        ] {
            assert!(AgentLink::parse(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn finder_accepts_only_local_folders() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("Unicode 🐦");
        std::fs::create_dir(&path).unwrap();
        let url = url::Url::from_directory_path(&path).unwrap();
        assert_eq!(folder_url(url.as_ref()), Some(directory(&path).unwrap()));
        assert_eq!(folder_url("file://other.example/etc"), None);
        assert_eq!(folder_url("https://example.test/"), None);
        assert_eq!(folder_url(&format!("{url}?open=true")), None);
        let file = path.join("note.txt");
        std::fs::write(&file, "").unwrap();
        assert_eq!(
            folder_url(url::Url::from_file_path(&file).unwrap().as_ref()),
            None
        );
    }
}
