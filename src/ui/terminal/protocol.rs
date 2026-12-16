//! Answer only fixed display queries. The host already handles device
//! attributes. Nothing here exposes the clipboard or echoes terminal data.
use super::*;
use gpui::component::ActiveTheme;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Colors {
    pub dark: bool,
}
impl Colors {
    pub fn foreground(self) -> u32 {
        if self.dark { 0xfafafa } else { 0x1a1a1e }
    }
    pub fn background(self) -> u32 {
        if self.dark { 0x181b1a } else { 0xffffff }
    }
    pub fn selection(self) -> u32 {
        if self.dark { 0x354d70 } else { 0xc7e0ff }
    }
    pub fn indexed(self, index: u8) -> u32 {
        const DARK: [u32; 16] = [
            0x23252e, 0xf57982, 0x8bd5a0, 0xebc580, 0x88afff, 0xc6a0f6, 0x83d5da, 0xd1d4df,
            0x757b8d, 0xff9ba2, 0xb3e7b8, 0xf4d799, 0xacc8ff, 0xe1bdff, 0xadebf1, 0xffffff,
        ];
        const LIGHT: [u32; 16] = [
            0x1d2026, 0xb52332, 0x166c38, 0x825200, 0x205bc8, 0x853da5, 0x086679, 0xbfc5cd,
            0x656b77, 0xdc3043, 0x238340, 0x9f6a00, 0x356cde, 0xa33fbe, 0x007b89, 0xeeeeee,
        ];
        if self.dark {
            DARK[index as usize]
        } else {
            LIGHT[index as usize]
        }
    }
}

#[derive(Default)]
pub(super) struct Reports {
    colors: Colors,
    report_mode: bool,
    live: bool,
    replies: Vec<u8>,
}

impl Reports {
    pub fn begin(&mut self, colors: Colors, live: bool) {
        self.live = live;
        if live && colors != self.colors && self.report_mode {
            self.colors = colors;
            self.mode();
        }
        self.colors = colors;
    }

    pub fn take(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.replies)
    }

    fn mode(&mut self) {
        let bytes = if self.colors.dark {
            b"\x1b[?997;1n"
        } else {
            b"\x1b[?997;2n"
        };
        if self.replies.len() < 1024 {
            self.replies.extend_from_slice(bytes);
        }
    }
}

impl vt100::Callbacks for Reports {
    fn unhandled_osc(&mut self, _: &mut vt100::Screen, params: &[&[u8]]) {
        if !self.live || self.replies.len() >= 1024 {
            return;
        }
        let [code, b"?"] = params else { return };
        let (n, color) = match *code {
            b"10" => (10, self.colors.foreground()),
            b"11" => (11, self.colors.background()),
            b"12" => (12, self.colors.foreground()),
            _ => return,
        };
        let channel = |shift: u32| ((color >> shift) & 255) * 257;
        let answer = format!(
            "\x1b]{n};rgb:{:04x}/{:04x}/{:04x}\x1b\\",
            channel(16),
            channel(8),
            channel(0)
        );
        self.replies.extend_from_slice(answer.as_bytes());
    }

    fn unhandled_csi(
        &mut self,
        _: &mut vt100::Screen,
        first: Option<u8>,
        second: Option<u8>,
        params: &[&[u16]],
        end: char,
    ) {
        if !self.live || first != Some(b'?') || second.is_some() {
            return;
        }
        match (params, end) {
            ([[996]], 'n') => self.mode(),
            ([[2031]], 'h') => {
                self.report_mode = true;
                self.mode();
            }
            ([[2031]], 'l') => self.report_mode = false,
            _ => {}
        }
    }
}

impl Desktop {
    /// Programmatic replies must neither scroll the viewport nor count as
    /// user activity. An observer or a background window cannot type them.
    fn respond(&self, pane: Pane, bytes: &[u8]) {
        if !bytes.is_empty()
            && self.drives_pane(pane)
            && let (Some(client), Some(slot)) = (&self.connection.client, self.pty(pane).slot)
        {
            let _ = client.terminal(slot, false, bytes);
        }
    }

    pub(in crate::ui) fn terminal_frame(
        &mut self,
        slot: u8,
        restore: bool,
        data: &[u8],
        w: &Window,
        cx: &Cx,
    ) {
        let Some(pane) = Pane::BOTH
            .into_iter()
            .find(|&p| self.pty(p).slot == Some(slot))
        else {
            return;
        };
        let colors = Colors {
            dark: cx.theme().is_dark(),
        };
        let live = !restore && w.is_window_active() && self.drives_pane(pane);
        let terminal = self.pty_mut(pane);
        terminal.write(restore, data, colors, live);
        let replies = terminal.parser.callbacks_mut().take();
        self.respond(pane, &replies);
    }

    pub(in crate::ui) fn sync_terminal_theme(&mut self, dark: bool, w: &Window) {
        if self.page != Page::Workspace || !w.is_window_active() {
            return;
        }
        for pane in Pane::BOTH {
            let terminal = self.pty_mut(pane);
            let reports = terminal.parser.callbacks_mut();
            if terminal.slot.is_some() && reports.colors.dark != dark {
                reports.begin(Colors { dark }, true);
                let replies = reports.take();
                self.respond(pane, &replies);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_only_live_palette_queries_and_requested_mode_changes() {
        let mut parser = vt100::Parser::new_with_callbacks(10, 80, 100, Reports::default());
        let light = Colors { dark: false };
        let dark = Colors { dark: true };
        parser.callbacks_mut().begin(light, false);
        parser.process(b"\x1b]10;?\x07\x1b[?996n\x1b[?2031h");
        parser.callbacks_mut().begin(dark, true);
        assert_eq!(parser.callbacks_mut().take(), b"");
        parser.process(b"\x1b]10;?\x07\x1b]11;");
        parser.process(b"?\x1b\\\x1b]12;?\x07\x1b[?996n");
        assert_eq!(parser.callbacks_mut().take(),b"\x1b]10;rgb:fafa/fafa/fafa\x1b\\\x1b]11;rgb:1818/1b1b/1a1a\x1b\\\x1b]12;rgb:fafa/fafa/fafa\x1b\\\x1b[?997;1n");
        parser.process(b"\x1b[?2031h");
        assert_eq!(parser.callbacks_mut().take(), b"\x1b[?997;1n");
        parser.callbacks_mut().begin(light, true);
        parser.callbacks_mut().begin(light, true);
        parser.process(b"\x1b]11;?\x07");
        assert_eq!(
            parser.callbacks_mut().take(),
            b"\x1b[?997;2n\x1b]11;rgb:ffff/ffff/ffff\x1b\\"
        );
        parser.process(b"\x1b[?2031l\x1b]52;c;?\x07\x1b]11;no\x07\x1b[c");
        parser.callbacks_mut().begin(dark, true);
        assert!(parser.callbacks_mut().take().is_empty());
    }

    #[test]
    fn output_cannot_generate_unbounded_replies() {
        let mut parser = vt100::Parser::new_with_callbacks(10, 80, 0, Reports::default());
        parser.callbacks_mut().begin(Colors::default(), true);
        parser.process(&b"\x1b]11;?\x07".repeat(4096));
        assert!(parser.callbacks().replies.len() <= 1050);
    }
}
