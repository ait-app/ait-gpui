//! Native hand-off to a locally installed editor. Both the root and the
//! selected file must belong to the current local workspace. Paths are data,
//! never command lines, and the host cannot choose the executable.
use super::*;
use anyhow::{Context as _, Result, ensure};
use std::{
    path::{Component, Path, PathBuf},
    process::Stdio,
};
use tokio::process::Command;

#[derive(Clone)]
struct EditorTarget {
    name: &'static str,
    path: PathBuf,
}

#[derive(Clone)]
struct Location {
    root: PathBuf,
    file: Option<PathBuf>,
}

impl Location {
    fn resolve(cwd: &str, relative: Option<&str>) -> Result<Self> {
        let root = Path::new(cwd);
        ensure!(
            root.is_absolute() && root.is_dir(),
            "Local workspace folder not found."
        );
        let root = root.canonicalize()?;
        let file = relative
            .map(|name| -> Result<_> {
                let path = Path::new(name);
                ensure!(
                    !name.is_empty()
                        && path
                            .components()
                            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir)),
                    "Choose an item in this workspace."
                );
                let path = root
                    .join(path)
                    .canonicalize()
                    .context("This item is no longer available.")?;
                ensure!(
                    path.starts_with(&root),
                    "This link points outside the workspace."
                );
                Ok(path)
            })
            .transpose()?;
        Ok(Self { root, file })
    }
    fn path(&self) -> &Path {
        self.file.as_deref().unwrap_or(&self.root)
    }
}

#[cfg(target_os = "macos")]
fn installed() -> Vec<EditorTarget> {
    let mut roots = vec![PathBuf::from("/Applications")];
    if let Some(home) = std::env::home_dir() {
        roots.push(home.join("Applications"));
    }
    let names = [
        ("VS Code", "Visual Studio Code"),
        ("VS Code Insiders", "Visual Studio Code - Insiders"),
        ("Cursor", "Cursor"),
        ("Zed", "Zed"),
        ("VSCodium", "VSCodium"),
        ("Windsurf", "Windsurf"),
        ("Kiro", "Kiro"),
        ("Trae", "Trae"),
        ("Antigravity", "Antigravity"),
        ("Sublime Text", "Sublime Text"),
        ("RustRover", "RustRover"),
        ("IntelliJ IDEA", "IntelliJ IDEA"),
        ("WebStorm", "WebStorm"),
        ("CLion", "CLion"),
        ("PyCharm", "PyCharm"),
        ("Android Studio", "Android Studio"),
        ("Xcode", "Xcode"),
    ];
    names
        .into_iter()
        .filter_map(|(name, bundle)| {
            let path = roots
                .iter()
                .map(|root| root.join(format!("{bundle}.app")))
                .find(|p| p.join("Contents/Info.plist").is_file())?;
            Some(EditorTarget { name, path })
        })
        .collect()
}

#[cfg(not(target_os = "macos"))]
fn installed() -> Vec<EditorTarget> {
    let search = std::env::var_os("PATH").unwrap_or_default();
    let roots = std::env::split_paths(&search)
        .filter(|p| p.is_absolute())
        .collect::<Vec<_>>();
    let names = [
        ("VS Code", "code"),
        ("VS Code Insiders", "code-insiders"),
        ("VSCodium", "codium"),
        ("Cursor", "cursor"),
        ("Zed", "zed"),
        ("Windsurf", "windsurf"),
        ("Kiro", "kiro"),
        ("Sublime Text", "subl"),
        ("Kate", "kate"),
        ("GNOME Text Editor", "gnome-text-editor"),
        ("IntelliJ IDEA", "idea"),
        ("WebStorm", "webstorm"),
        ("CLion", "clion"),
        ("PyCharm", "pycharm"),
    ];
    names
        .into_iter()
        .filter_map(|(name, file)| {
            let path = roots
                .iter()
                .map(|root| root.join(format!("{file}{}", std::env::consts::EXE_SUFFIX)))
                .find(|p| executable(p))?;
            Some(EditorTarget { name, path })
        })
        .collect()
}

#[cfg(all(unix, not(target_os = "macos")))]
fn executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}
#[cfg(not(unix))]
fn executable(path: &Path) -> bool {
    path.is_file()
}

impl EditorTarget {
    fn command(&self, location: &Location) -> Command {
        #[cfg(target_os = "macos")]
        let mut cmd = {
            let mut cmd = Command::new("/usr/bin/open");
            cmd.arg("-a").arg(&self.path);
            cmd
        };
        #[cfg(not(target_os = "macos"))]
        let mut cmd = Command::new(&self.path);
        #[cfg(target_os = "linux")]
        crate::graphics::restore_for_child(&mut cmd);
        cmd.arg(&location.root);
        if let Some(path) = &location.file
            && path != &location.root
        {
            cmd.arg(path);
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .env_remove("AIT_SERVER_TOKEN")
            .env_remove("AIT_GPUI_URL");
        cmd
    }
}

impl Desktop {
    pub(super) fn open_external(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.workspace().is_none() {
            self.fail("Choose a local workspace first.");
            return;
        }
        let file = match self.tab() {
            Tab::File(p) | Tab::Changes(p) => Some(p.clone()),
            _ => None,
        };
        self.pick_editor(self.cwd().to_owned(), file, w, cx);
    }
    pub(super) fn editor_choice(&self, cwd: &str, file: Option<&str>) -> Option<Choice> {
        if !self.local() {
            return None;
        }
        let path = cwd.to_owned();
        let name = file.map(str::to_owned);
        Some(Choice::new(
            "external-link",
            tr("Open in editor…"),
            file.unwrap_or(cwd),
            move |s, w, cx| {
                s.pick_editor(path.clone(), name.clone(), w, cx);
            },
        ))
    }
    fn pick_editor(&mut self, cwd: String, file: Option<String>, w: &mut Window, cx: &mut Cx) {
        if !self.local() {
            self.fail("Only local workspaces can open in a desktop editor.");
            return;
        }
        let host = self.host_id().to_owned();
        let workspace = self.workspace.clone();
        let query = cx.background_executor().spawn(async move {
            Location::resolve(&cwd, file.as_deref()).map(|target| (target, installed()))
        });
        cx.spawn_in(w, async move |view, cx| {
            let choices = query.await;
            let _ = view.update_in(cx, |s, w, cx| {
                if !s.local()
                    || s.host_id() != host
                    || s.workspace != workspace
                    || s.modal.is_some()
                {
                    return;
                }
                let (location, editors) = match choices {
                    Ok(pair) => pair,
                    Err(e) => {
                        s.fail(e.to_string());
                        cx.notify();
                        return;
                    }
                };
                let heading = if location.file.is_some() {
                    "Open saved item in…"
                } else {
                    "Open workspace in…"
                };
                let mut choices = Vec::new();
                for editor in editors {
                    let destination = location.clone();
                    let hint = location
                        .path()
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned();
                    choices.push(Choice::new(
                        "file-code",
                        editor.name,
                        hint,
                        move |s, _, cx| {
                            let editor = editor.clone();
                            let mut cmd = editor.command(&destination);
                            let status =
                                s.services.runtime.spawn(async move { cmd.status().await });
                            cx.spawn(async move |view, cx| {
                                if !matches!(status.await,Ok(Ok(status)) if status.success()) {
                                    let _ = view.update(cx, |s, cx| {
                                        s.fail(format!("Unable to open {}.", editor.name));
                                        cx.notify();
                                    });
                                }
                            })
                            .detach();
                        },
                    ));
                }
                let path = location.path().to_path_buf();
                choices.push(Choice::new(
                    "folder-open",
                    tr("Reveal in file manager"),
                    path.display().to_string(),
                    move |_, _, cx| cx.reveal_path(&path),
                ));
                s.picker(heading, choices, w, cx);
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn editor_arguments_keep_paths_intact_and_reject_traversal() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Test project");
        std::fs::create_dir(&root).unwrap();
        let name = "--path with spaces & punctuation.txt";
        std::fs::write(root.join(name), "code").unwrap();
        let cwd = root.to_str().unwrap();
        let target = Location::resolve(cwd, Some(name)).unwrap();
        let editor = EditorTarget {
            name: "Test",
            path: root.join("Test Editor"),
        };
        let cmd = editor.command(&target);
        let args = cmd.as_std().get_args().collect::<Vec<_>>();
        assert_eq!(args[args.len() - 2], target.root.as_os_str());
        assert_eq!(args.last().unwrap(), &target.path().as_os_str());
        assert!(Location::resolve(cwd, Some(cwd)).is_err());
        assert!(Location::resolve(cwd, Some("..")).is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(temp.path(), root.join("outside")).unwrap();
            assert!(Location::resolve(cwd, Some("outside")).is_err());
        }
    }
}
