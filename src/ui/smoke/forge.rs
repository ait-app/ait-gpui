//! The daemon only sees the fixture's gh and disposable local clone.
use super::*;

impl Harness {
    fn open_fixture_request(&mut self) -> Result<()> {
        self.click("branch")?;
        self.choose("Pull request status")?;
        self.until("current PR from the test host", |s| {
            s.modal.as_ref().is_some_and(|m| {
                m.reader_has("Documentation build")
                    && m.reader_has("github.com/offline/sample/pull/12")
            })
        })
    }
    pub(super) fn verify_forge(&mut self, fixture: &Fixture) -> Result<()> {
        let home = fixture.cwd.parent().unwrap();
        let log = home.join("offline-merges");
        let updated = home.join("new-head");
        ensure!(self.update(|s, _, _| s.services.ephemeral
            && std::path::Path::new(s.cwd()) == home.join("example checkout/sample"))?);
        self.update(|s, _, _| s.notice = None)?;
        self.click("branch")?;
        self.choose("Switch branch")?;
        self.input("tria")?;
        self.until("live branch search found the remote branch", |s| {
            s.modal
                .as_ref()
                .is_some_and(|m| m.picker_has("trial") && !m.picker_has("main"))
        })?;
        self.snapshot("branches")?;
        self.press("enter")?;
        self.update(|s, w, cx| {
            let other = s
                .dir
                .workspaces
                .rows
                .keys()
                .find(|id| **id != s.workspace)
                .unwrap()
                .clone();
            let original = std::mem::replace(&mut s.workspace, other);
            s.accept_modal(w, cx);
            s.workspace = original;
        })?;
        self.until("stale branch switch cannot change another workspace", |s| {
            s.notice
                .as_ref()
                .is_some_and(|n| n.0.contains("checkout changed"))
        })?;
        self.update(|s, w, cx| {
            s.notice = None;
            let pid = s.workspace().unwrap().project_id.clone();
            s.workspace_options(&pid, w, cx);
        })?;
        self.choose("Check out a branch")?;
        self.input("origin/trial")?;
        self.until("project worktree search resolves an origin name", |s| {
            s.modal.as_ref().is_some_and(|m| m.picker_has("trial"))
        })?;
        self.press("enter")?;
        self.click("submit-dialog")?;
        self.until("selected branch continued to workspace launch", |s| {
            s.modal
                .as_ref()
                .is_some_and(|m| m.picker_has("Open workspace"))
        })?;
        self.press("escape")?;
        self.click("branch")?;
        self.choose("Search issues")?;
        self.input("guide")?;
        self.click("submit-dialog")?;
        self.until("repository issues and PRs", |s| {
            s.modal.as_ref().is_some_and(|m| {
                m.picker_has("Getting started guide") && m.picker_has("Improve the documentation")
            })
        })?;
        self.choose("Getting started guide")?;
        self.until("repository issue content", |s| {
            s.modal
                .as_ref()
                .is_some_and(|m| m.reader_has("Show installation steps"))
        })?;
        self.press("escape")?;
        self.open_fixture_request()?;
        self.snapshot("pull-request")?;
        self.click(("reader-option", 0usize))?;
        self.choose("Documentation build")?;
        self.until("check run annotation", |s| {
            s.modal.as_ref().is_some_and(|m| {
                m.reader_has("Missing introduction") && m.reader_has("Broken documentation link")
            })
        })?;
        self.snapshot("check-results")?;
        self.click(("reader-option", 0usize))?;
        self.click(("reader-option", 1usize))?;
        self.until("inline review thread and approval", |s| {
            s.modal.as_ref().is_some_and(|m| {
                m.reader_has("Ready for release")
                    && m.reader_has("README.md:1")
                    && m.reader_has("Consider a heading")
            })
        })?;
        self.snapshot("thread")?;
        self.click(("reader-option", 0usize))?;
        self.click(("reader-option", 2usize))?;
        self.choose("Squash and merge")?;
        ensure!(!log.exists());
        self.press("escape")?;
        ensure!(!log.exists());
        self.open_fixture_request()?;
        self.click(("reader-option", 2usize))?;
        self.choose("Squash and merge")?;
        std::fs::write(&updated, "new revision")?;
        self.click("submit-dialog")?;
        self.until("a new commit invalidates the confirmation", |s| {
            s.notice
                .as_ref()
                .is_some_and(|n| n.0.contains("pull request changed"))
        })?;
        ensure!(!log.exists());
        self.open_fixture_request()?;
        self.click(("reader-option", 2usize))?;
        self.choose("Enable auto-merge · Squash and merge")?;
        self.click("submit-dialog")?;
        self.until("mock auto-merge command", |s| {
            s.notice
                .as_ref()
                .is_some_and(|n| n.0.contains("Auto-merge update completed"))
        })?;
        ensure!(std::fs::read_to_string(&log)?.trim() == "pr merge 12 --auto --squash");
        self.open_fixture_request()?;
        self.click(("reader-option", 2usize))?;
        self.choose("Disable auto-merge")?;
        self.click("submit-dialog")?;
        self.until("disable auto-merge on the fixture", |s| {
            s.view().is_some_and(|v| !v.git_busy)
                && log.is_file()
                && std::fs::read_to_string(&log).is_ok_and(|t| t.contains("--disable-auto"))
        })?;
        self.open_fixture_request()?;
        self.click(("reader-option", 2usize))?;
        self.choose("Rebase and merge")?;
        self.click("submit-dialog")?;
        self.until("confirmed merge on the disposable host", |s| {
            s.notice
                .as_ref()
                .is_some_and(|n| n.0.contains("Merge pull request completed"))
        })?;
        ensure!(
            std::fs::read_to_string(log)?.lines().collect::<Vec<_>>()
                == [
                    "pr merge 12 --auto --squash",
                    "pr merge 12 --disable-auto",
                    "pr merge 12 --rebase"
                ]
        );
        Ok(())
    }
}
