use super::mouse::Pointer;
use super::*;
use gpui::{
    EntityInputHandler, Keystroke, MouseDownEvent, MouseMoveEvent, ScrollEvent, UTF16Selection,
};
use std::ops::Range;

fn encode_key(key: &Keystroke, application: bool) -> Option<Vec<u8>> {
    let m = key.modifiers;
    if m.platform {
        return None;
    }
    let symbol = key.key.as_str();
    let value = match symbol {
        "enter" | "return" => "\r",
        "shift-tab" => "\x1b[Z",
        "tab" if m.shift => "\x1b[Z",
        "tab" => "\t",
        "backspace" if m.alt => "\x1b\x7f",
        "backspace" => "\x7f",
        "delete" => "\x1b[3~",
        "insert" => "\x1b[2~",
        "escape" => "\x1b",
        "pageup" => "\x1b[5~",
        "pagedown" => "\x1b[6~",
        "up" | "down" | "right" | "left" | "home" | "end" => {
            let suffix = match symbol {
                "up" => "A",
                "down" => "B",
                "right" => "C",
                "left" => "D",
                "home" => "H",
                _ => "F",
            };
            let modifier = 1 + u8::from(m.shift) + 2 * u8::from(m.alt) + 4 * u8::from(m.control);
            return Some(
                if modifier != 1 {
                    format!("\x1b[1;{modifier}{suffix}")
                } else if application {
                    format!("\x1bO{suffix}")
                } else {
                    format!("\x1b[{suffix}")
                }
                .into_bytes(),
            );
        }
        "f1" => "\x1bOP",
        "f2" => "\x1bOQ",
        "f3" => "\x1bOR",
        "f4" => "\x1bOS",
        "f5" => "\x1b[15~",
        "f6" => "\x1b[17~",
        "f7" => "\x1b[18~",
        "f8" => "\x1b[19~",
        "f9" => "\x1b[20~",
        "f10" => "\x1b[21~",
        "f11" => "\x1b[23~",
        "f12" => "\x1b[24~",
        "space" if m.control => "\x00",
        _ if m.control && symbol.len() == 1 => {
            let byte = symbol.as_bytes()[0].to_ascii_uppercase();
            return match byte {
                b'@'..=b'_' => Some(vec![byte & 0x1f]),
                b'?' => Some(vec![127]),
                _ => None,
            };
        }
        _ if m.alt && symbol.len() == 1 && key.key_char.is_none() => {
            return Some(format!("\x1b{symbol}").into_bytes());
        }
        // Printable input, including combining marks and IME commits, goes
        // through the platform input handler exactly once.
        _ => return None,
    };
    Some(value.as_bytes().to_vec())
}

fn paste_bytes(value: &str, bracketed: bool) -> Vec<u8> {
    let text = value.replace("\r\n", "\n").replace('\r', "\n");
    if bracketed {
        format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', "")).into_bytes()
    } else {
        text.replace('\n', "\r").into_bytes()
    }
}

impl Desktop {
    pub(super) fn terminal_key(
        &mut self,
        pane: Pane,
        event: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if !self.pty(pane).marked.is_empty() {
            return;
        }
        let key = &event.keystroke;
        let m = key.modifiers;
        let modifier = m.platform || (m.shift && m.control);
        let symbol = key.key.as_str();
        if modifier && symbol == "v" {
            self.paste_terminal(pane, w, cx);
        } else if modifier && symbol == "c" {
            self.copy_terminal(pane, cx);
        } else if modifier && symbol == "a" {
            self.select_terminal(pane, cx);
        } else if m.shift && matches!(symbol, "pageup" | "pagedown") {
            let amount = self.pty(pane).parser.screen().size().0 as isize;
            self.pty_mut(pane)
                .scroll(if symbol == "pageup" { amount } else { -amount });
        } else if let Some(data) =
            encode_key(key, self.pty(pane).parser.screen().application_cursor())
        {
            self.send_terminal(pane, &data);
        } else {
            return;
        }
        cx.stop_propagation();
        w.prevent_default();
        cx.notify();
    }
    pub(super) fn paste_terminal(&mut self, pane: Pane, w: &mut Window, cx: &mut Cx) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.send_paste(pane, text, w, cx);
        }
    }
    fn send_paste(&mut self, pane: Pane, value: String, w: &mut Window, cx: &mut Cx) {
        if value.len() > 512 * 1024 {
            self.fail("Terminal paste exceeds 512 KiB.");
            return;
        }
        let bracketed = self.pty(pane).parser.screen().bracketed_paste();
        let data = paste_bytes(&value, bracketed);
        if !bracketed
            && (value.contains(['\r', '\n', '\x1b'])
                || value.chars().any(|c| c.is_control() && c != '\t'))
        {
            let target = self.terminal_id(pane).map(str::to_owned);
            let slot = self.pty(pane).slot;
            self.confirm(
                "Paste into the terminal?",
                format!(
                    "The shell can run pasted commands immediately.\n\n{}",
                    label(&value, 360)
                ),
                tr("Paste"),
                w,
                cx,
                move |s, _, _| {
                    if slot.is_some()
                        && s.pty(pane).slot == slot
                        && s.terminal_id(pane) == target.as_deref()
                    {
                        s.send_terminal(pane, &data);
                    }
                },
            );
        } else {
            self.send_terminal(pane, &data);
        }
        cx.notify();
    }
    pub(super) fn copy_terminal(&mut self, pane: Pane, cx: &mut Cx) {
        let text = self
            .pty(pane)
            .selected_text()
            .unwrap_or_else(|| self.pty(pane).parser.screen().contents());
        self.copy(text, cx);
        cx.notify();
    }
    pub(super) fn select_terminal(&mut self, pane: Pane, cx: &mut Cx) {
        let (r, c) = self.pty(pane).parser.screen().size();
        self.pty_mut(pane).selection = Some((0, usize::from(r) * usize::from(c) - 1));
        cx.notify();
    }
    pub(super) fn terminal_scroll(
        &mut self,
        pane: Pane,
        event: &ScrollEvent,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let h = self.pty(pane).geometry.get().cell_h.max(1.);
        self.pty_mut(pane).scroll_amount += f32::from(event.delta.pixel_delta(px(h)).y) / h;
        let offset = self.pty(pane).scroll_amount.trunc();
        self.pty_mut(pane).scroll_amount -= offset;
        if offset != 0. {
            if !w.is_window_active()
                || !self.pty(pane).focus.is_focused(w)
                || !self.forward_mouse(
                    pane,
                    Pointer::Wheel(offset as isize),
                    event.position,
                    event.modifiers,
                )
            {
                self.pty_mut(pane).scroll(offset as isize);
            }
            cx.notify();
        }
        cx.stop_propagation();
    }
    pub(super) fn terminal_press(
        &mut self,
        pane: Pane,
        e: &MouseDownEvent,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        self.pty(pane).focus.focus(w, cx);
        self.fit_terminal(pane, true);
        if self.forward_mouse(pane, Pointer::Press(e.button), e.position, e.modifiers) {
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if e.button == MouseButton::Right {
            self.terminal_menu(pane, w, cx);
            return;
        }
        if e.button != MouseButton::Left {
            return;
        }
        self.pty_mut(pane).dragging = true;
        let screen = self.pty(pane).parser.screen();
        let index = self
            .pty(pane)
            .geometry
            .get()
            .index(e.position, screen.size());
        let width = usize::from(screen.size().1);
        let row = index / width;
        let mut start = index;
        let mut end = index;
        if e.click_count >= 3 {
            start = row * width;
            end = start + width - 1;
        } else if e.click_count == 2 {
            let is_word = |i: usize| {
                screen
                    .cell(row as u16, (i % width) as u16)
                    .is_some_and(|cell| cell.has_contents() && !cell.contents().trim().is_empty())
            };
            while start > row * width && is_word(start - 1) {
                start -= 1
            }
            while end < (row + 1) * width - 1 && is_word(end + 1) {
                end += 1
            }
        }
        self.pty_mut(pane).selection = Some((start, end));
        cx.notify();
    }
    pub(super) fn terminal_drag(
        &mut self,
        pane: Pane,
        e: &MouseMoveEvent,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if self.pty(pane).focus.is_focused(w) && w.is_window_active() && !self.pty(pane).dragging {
            self.forward_mouse(
                pane,
                Pointer::Move(e.pressed_button),
                e.position,
                e.modifiers,
            );
        }
        if self.pty(pane).dragging
            && e.pressed_button == Some(MouseButton::Left)
            && let Some((start, _)) = self.pty(pane).selection
        {
            let end = self
                .pty(pane)
                .geometry
                .get()
                .index(e.position, self.pty(pane).parser.screen().size());
            self.pty_mut(pane).selection = Some((start, end));
            cx.notify();
        }
    }
    pub(super) fn terminal_release(
        &mut self,
        pane: Pane,
        e: &gpui::MouseUpEvent,
        _: &mut Window,
        cx: &mut Cx,
    ) {
        self.forward_mouse(pane, Pointer::Release(e.button), e.position, e.modifiers);
        if e.button != MouseButton::Left {
            return;
        }
        self.pty_mut(pane).dragging = false;
        if self.pty(pane).selection.is_some_and(|(a, b)| a == b) {
            self.pty_mut(pane).selection = None;
        }
        cx.notify();
    }
}

// The terminal owns only the in-progress composition. The shell owns the
// actual line buffer. Never echo a committed character locally.
impl EntityInputHandler for Desktop {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        w: &mut Window,
        _: &mut Cx,
    ) -> Option<String> {
        let utf16 = self
            .pty(self.input_pane(w))
            .marked
            .encode_utf16()
            .collect::<Vec<_>>();
        let sub = range.start.min(utf16.len())..range.end.min(utf16.len());
        *adjusted = Some(sub.clone());
        utf16.get(sub).map(String::from_utf16_lossy)
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        w: &mut Window,
        _: &mut Cx,
    ) -> Option<UTF16Selection> {
        let index = self.pty(self.input_pane(w)).marked.encode_utf16().count();
        Some(UTF16Selection {
            range: index..index,
            reversed: false,
        })
    }
    fn marked_text_range(&self, w: &mut Window, _: &mut Cx) -> Option<Range<usize>> {
        (!self.pty(self.input_pane(w)).marked.is_empty())
            .then(|| 0..self.pty(self.input_pane(w)).marked.encode_utf16().count())
    }
    fn unmark_text(&mut self, w: &mut Window, cx: &mut Cx) {
        self.pty_mut(self.input_pane(w)).marked.clear();
        cx.notify();
    }
    fn paste(&mut self, item: ClipboardItem, w: &mut Window, cx: &mut Cx) {
        if let Some(value) = item.text() {
            self.send_paste(self.input_pane(w), value, w, cx);
        }
    }
    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        self.pty_mut(self.input_pane(w)).marked.clear();
        if !text.is_empty()
            && self.page == Page::Workspace
            && self.terminal_id(self.input_pane(w)).is_some()
            && self.pty(self.input_pane(w)).focus.is_focused(w)
            && self.modal.is_none()
        {
            self.send_terminal(self.input_pane(w), text.as_bytes());
        }
        cx.notify();
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        self.pty_mut(self.input_pane(w)).marked = text.to_owned();
        cx.notify();
    }
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        w: &mut Window,
        _: &mut Cx,
    ) -> Option<Bounds<Pixels>> {
        let grid = self.pty(self.input_pane(w)).geometry.get();
        let (row, col) = self
            .pty(self.input_pane(w))
            .parser
            .screen()
            .cursor_position();
        Some(Bounds::new(
            grid.point(row, col),
            size(px(grid.cell_w), px(grid.cell_h)),
        ))
    }
    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Cx,
    ) -> Option<usize> {
        Some(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn terminal_keyboard_and_input_methods_are_disjoint() {
        let encode =
            |k: &'static str, application| encode_key(&Keystroke::parse(k).unwrap(), application);
        assert_eq!(encode("ctrl-c", false), Some(vec![3]));
        assert_eq!(encode("up", true).unwrap(), b"\x1bOA");
        assert_eq!(encode("up", false).unwrap(), b"\x1b[A");
        assert_eq!(encode("ctrl-right", true).unwrap(), b"\x1b[1;5C");
        assert_eq!(encode("x", false), None);
        assert_eq!(encode("cmd-q", false), None);
    }
    #[test]
    fn bracketed_paste_keeps_text_inside_the_envelope() {
        assert_eq!(paste_bytes("a\r\nb", false), b"a\rb");
        assert_eq!(
            paste_bytes("a\x1b[201~\nb", true),
            b"\x1b[200~a[201~\nb\x1b[201~"
        );
    }
}
