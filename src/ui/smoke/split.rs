use super::*;

impl Harness {
    pub(super) fn verify_shell_startup(&mut self, fixture: &Fixture) -> Result<()> {
        self.resize(850., 648.)?;
        for (pane, name) in [
            (Pane::Main, "main"),
            (Pane::Split, "bottom"),
            (Pane::Split, "right"),
        ] {
            if name == "right" {
                self.update(|s, w, cx| {
                    s.close_split(w, cx);
                    s.view_mut().split_right = true;
                })?;
                self.resize(1460., 870.)?;
            }
            let report = fixture.cwd.join(format!("first-{name}"));
            let script = format!("stty size >first-{name}; exec /bin/sh");
            self.update(|s, _, _| {
                s.spawn_shell(
                    s.workspace.clone(),
                    json!({"command":"/bin/sh", "args":["-c",script]}),
                    Some(pane),
                )
            })?;
            self.until(&format!("{name} shell received initial size"), |s| {
                let pty = s.pty(pane);
                pty.slot.is_some() && pty.size_matches() && report.is_file()
            })?;
            // Wait until after the new pane has completed layout. A resize cannot
            // change the size the child already wrote to disk.
            self.frame()?;
            self.frame()?;
            let (rows, cols) = self.update(|s, _, _| s.pty(pane).measured_size())?;
            let first = std::fs::read_to_string(&report)?;
            ensure!(
                first.trim() == format!("{rows} {cols}"),
                "{name} started at {first:?}, rendered at {rows} {cols}"
            );
            ensure!((rows, cols) != (24, 80));
            eprintln!("✓ {name} PTY started at its visible {cols} × {rows}");
        }
        Ok(())
    }

    pub(super) fn verify_split(&mut self, fixture: &Fixture) -> Result<()> {
        // The shell reports the real kernel PTY size, independent of either
        // local parser. It must keep matching after the other pane takes focus.
        let size = fixture.cwd.join("native-main-size");
        std::fs::write(
            fixture.cwd.join("native-winch.sh"),
            r#"i=0
while [ "$i" -lt 180 ]; do
    stty size >native-main-size
    sleep 0.1
    i=$((i+1))
done
"#,
        )?;
        self.input("/bin/sh native-winch.sh")?;
        self.press("enter")?;
        let matches = |t: &TerminalView| {
            let (rows, cols) = t.measured_size();
            let report = std::fs::read_to_string(&size).unwrap_or_default();
            report.trim() == format!("{rows} {cols}") && t.size_matches()
        };
        self.until("initial terminal size agrees with stty", |s| {
            matches(&s.terminal)
        })?;
        let (full, main) = self.update(|s, _, _| (s.terminal.measured_size(), s.tab().clone()))?;
        self.click("terminal-split")?;
        self.choose("New terminal")?;
        self.until(
            "two independent PTY streams resized while focus moved",
            |s| {
                s.terminal.slot.is_some()
                    && s.lower_terminal.slot.is_some()
                    && s.terminal.slot != s.lower_terminal.slot
                    && s.lower_terminal.size_matches()
                    && s.terminal.measured_size().0 < full.0
                    && matches(&s.terminal)
            },
        )?;
        self.input("printf 'lower-%s\\n' ready")?;
        self.press("enter")?;
        self.until("input only reached the lower shell", |s| {
            s.lower_terminal.contents().contains("lower-ready")
                && !s.terminal.contents().contains("lower-ready")
        })?;
        self.snapshot("split")?;
        let (slots, lower_size) = self.update(|s, _, _| {
            (
                (s.terminal.slot, s.lower_terminal.slot),
                s.lower_terminal.measured_size(),
            )
        })?;
        self.press("cmd-\\")?;
        self.until("split to the right preserves both PTYs", |s| {
            s.view().unwrap().split_right
                && s.lower_terminal.measured_size().0 > lower_size.0
                && s.terminal.measured_size().1 < full.1
                && s.lower_terminal.size_matches()
                && (s.terminal.slot, s.lower_terminal.slot) == slots
                && matches(&s.terminal)
        })?;
        self.snapshot("split-right")?;
        self.press("cmd-shift-f")?;
        self.until("focus mode maximizes the active split", |s| {
            s.focus_mode == Some(Pane::Split)
                && s.lower_terminal.measured_size().1 > full.1
                && s.lower_terminal.size_matches()
                && (s.terminal.slot, s.lower_terminal.slot) == slots
        })?;
        self.snapshot("terminal-focus")?;
        self.input("printf 'focus-%s\\n' ok")?;
        self.press("enter")?;
        self.until("only the visible pane receives keyboard input", |s| {
            s.lower_terminal.contents().contains("focus-ok")
                && !s.terminal.contents().contains("focus-ok")
        })?;
        self.press("cmd-shift-f")?;
        self.until("focus mode restores both panes", |s| {
            s.focus_mode.is_none()
                && s.terminal.measured_size().1 < full.1
                && s.lower_terminal.size_matches()
        })?;
        self.resize(720., 540.)?;
        self.until("narrow windows stack the panes", |s| {
            s.terminal.measured_size().0 < full.0
                && s.terminal.size_matches()
                && s.lower_terminal.size_matches()
        })?;
        self.resize(1340., 846.)?;
        self.until("wider windows restore the side-by-side split", |s| {
            s.view().unwrap().split_right
                && s.terminal.measured_size().0 == full.0
                && s.terminal.measured_size().1 < full.1
                && s.terminal.size_matches()
        })?;
        self.press("cmd-shift-\\")?;
        self.until("stacked split retains the live shell", |s| {
            !s.view().unwrap().split_right
                && s.lower_terminal.measured_size() == lower_size
                && s.lower_terminal.size_matches()
                && (s.terminal.slot, s.lower_terminal.slot) == slots
        })?;
        self.press("cmd-f")?;
        self.input("lower-ready")?;
        self.until("find targets the focused terminal", |s| {
            s.terminal.find_status().is_none()
                && s.lower_terminal
                    .find_status()
                    .is_some_and(|(label, _)| label.contains('1'))
        })?;
        self.press("escape")?;
        self.click("pty")?;
        self.press("ctrl-c")?;
        self.input("printf 'upper-%s\\n' ready")?;
        self.press("enter")?;
        self.until("focus moved back to the upper shell", |s| {
            s.terminal.contents().contains("upper-ready")
                && !s.lower_terminal.contents().contains("upper-ready")
        })?;
        let (lower, slot) = self.update(|s, w, cx| {
            let id = s.split_id().unwrap().to_owned();
            let slot = s.lower_terminal.slot;
            s.open_tab(Tab::Note, w, cx);
            (id, slot)
        })?;
        self.click("split-pty")?;
        self.input("printf 'still-%s\\n' live")?;
        self.press("enter")?;
        self.until("lower shell survives source tab changes", |s| {
            s.terminal.slot.is_none()
                && s.lower_terminal.slot == slot
                && s.lower_terminal.contents().contains("still-live")
        })?;
        self.update(|s, _, _| s.notice = None)?;
        self.snapshot("notepad-terminal")?;
        self.update(|s, w, cx| s.show_page(Page::Board, w, cx))?;
        self.until("hidden terminal detaches", |s| {
            s.lower_terminal.slot.is_none()
        })?;
        self.click("back")?;
        self.until("returning restores lower shell", |s| {
            s.split_id() == Some(lower.as_str())
                && s.lower_terminal.contents().contains("still-live")
        })?;
        self.click("split-pty")?;
        self.press("cmd-w")?;
        self.until("close lower pane leaves terminal available", |s| {
            s.split_id().is_none()
                && s.lower_terminal.slot.is_none()
                && s.tab() == &Tab::Note
                && s.view()
                    .unwrap()
                    .tabs
                    .contains(&Tab::Terminal(lower.clone()))
        })?;
        self.update(|s, w, cx| s.open_tab(main, w, cx))?;
        self.until("main terminal returns to full height", |s| {
            s.terminal.slot.is_some()
                && s.terminal.measured_size() == full
                && s.terminal.size_matches()
        })?;
        Ok(())
    }
}

impl Harness {
    pub(super) fn verify_terminal_palette(&mut self, fixture: &Fixture) -> Result<()> {
        let output = fixture.cwd.join("native-theme-result");
        let first = b"\x1b]11;rgb:ffff/ffff/ffff\x1b\\\x1b[?997;2n";
        let switched = b"\x1b[?997;1n";
        let expected = [first.as_slice(), switched.as_slice()].concat();
        std::fs::write(
            fixture.cwd.join("native-theme.sh"),
            format!(
                r#"settings=$(stty -g)
trap 'printf "\033[?2031l"; stty "$settings"' EXIT
stty raw -echo min 0 time 60
printf '\033]11;?\007\033[?2031h'
dd bs=1 count={} of=native-theme-result 2>/dev/null
printf 'palette-done\r\n'
"#,
                expected.len()
            ),
        )?;
        self.input("/bin/sh native-theme.sh")?;
        self.press("enter")?;
        self.until("live TUI queried the displayed light background", |_| {
            std::fs::read(&output).ok().as_deref() == Some(first)
        })?;
        self.update(|_, w, cx| apply_theme(Appearance::Dark, Some(w), cx))?;
        self.until("TUI notified once when switching to dark mode", |s| {
            std::fs::read(&output).is_ok_and(|bytes| bytes == expected)
                && s.terminal.contents().contains("palette-done")
        })?;
        self.snapshot("dark-terminal")?;
        self.update(|_, w, cx| apply_theme(Appearance::Light, Some(w), cx))?;
        Ok(())
    }
}

impl Harness {
    pub(super) fn verify_retained_terminal(&mut self) -> Result<()> {
        let (id, subscription) = self.update(|s, _, _| {
            (
                s.terminal_id(Pane::Main).unwrap().to_owned(),
                s.connection.subscriptions[&Stream::Terminal].clone(),
            )
        })?;
        self.input("sleep 0.4; printf 'hidden-%s\\n' output")?;
        self.press("enter")?;
        self.update(|s, w, cx| s.open_tab(Tab::Note, w, cx))?;
        self.until("inactive terminal indicates new output", |s| {
            s.retained.unread(&id)
        })?;
        let tab = Tab::Terminal(id.clone());
        self.update(|s, w, cx| s.open_tab(tab.clone(), w, cx))?;
        self.until("same stream and live output after switching tabs", |s| {
            s.connection.subscriptions.get(&Stream::Terminal) == Some(&subscription)
                && !s.retained.unread(&id)
                && s.terminal.contents().contains("hidden-output")
        })?;
        self.update(|s, w, cx| {
            s.open_tab(Tab::Note, w, cx);
            s.close_tab(tab.clone(), w, cx);
            s.open_tab(tab.clone(), w, cx);
        })?;
        self.until(
            "closing the tab released the retained subscription but kept the PTY",
            |s| {
                s.connection
                    .subscriptions
                    .get(&Stream::Terminal)
                    .is_some_and(|id| id != &subscription)
                    && s.terminal.contents().contains("hidden-output")
            },
        )?;
        Ok(())
    }
}
