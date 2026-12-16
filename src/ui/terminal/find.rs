//! Search the vt100 grid in bounded chunks. The projection uses cell indices,
//! so matching a combining mark or a CJK glyph always selects the whole cell.
use super::*;
use gpui::Focusable;
use std::collections::VecDeque;

const MATCH_LIMIT: usize = 1000;
const QUERY_LIMIT: usize = 512;
const CELLS_PER_STEP: usize = 96_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Hit {
    start: usize,
    end: usize,
}

#[derive(Default)]
struct Results {
    matches: VecDeque<Hit>,
    limited: bool,
    history: usize,
}

struct Scan {
    needle: Vec<char>,
    border: Vec<usize>,
    matched: usize,
    cells: VecDeque<usize>,
    next: usize,
    result: Results,
}

impl Scan {
    fn new(screen: &mut vt100::Screen, query: &str) -> Self {
        let offset = screen.scrollback();
        screen.set_scrollback(usize::MAX);
        let history = screen.scrollback();
        screen.set_scrollback(offset);
        let needle: Vec<char> = query.chars().flat_map(char::to_lowercase).collect();
        // Prefix lengths let us match across soft wraps and page boundaries
        // without keeping a copy of long lines or rescanning the scrollback.
        let mut border = vec![0; needle.len()];
        let mut prefix = 0;
        for i in 1..needle.len() {
            while prefix > 0 && needle[prefix] != needle[i] {
                prefix = border[prefix - 1];
            }
            if needle[prefix] == needle[i] {
                prefix += 1;
            }
            border[i] = prefix;
        }
        Self {
            cells: VecDeque::with_capacity(needle.len()),
            needle,
            border,
            matched: 0,
            next: 0,
            result: Results {
                history,
                ..Default::default()
            },
        }
    }
    fn character(&mut self, ch: char, start: usize, end: usize) {
        if self.cells.len() == self.needle.len() {
            self.cells.pop_front();
        }
        self.cells.push_back(start);
        while self.matched > 0 && self.needle[self.matched] != ch {
            self.matched = self.border[self.matched - 1];
        }
        if self.needle[self.matched] == ch {
            self.matched += 1;
        }
        if self.matched == self.needle.len() {
            if self.result.matches.len() == MATCH_LIMIT {
                self.result.matches.pop_front();
                self.result.limited = true;
            }
            self.result.matches.push_back(Hit {
                start: self.cells[0],
                end,
            });
            self.matched = 0;
        }
    }

    fn row(&mut self, screen: &vt100::Screen, row: u16, line: &str) {
        let cols = screen.size().1;
        let origin = self.next * usize::from(cols);
        if line.is_ascii() {
            for (col, byte) in line.bytes().enumerate() {
                self.character(
                    char::from(byte.to_ascii_lowercase()),
                    origin + col,
                    origin + col,
                );
            }
        } else {
            for col in 0..cols {
                let Some(cell) = screen.cell(row, col) else {
                    break;
                };
                if cell.is_wide_continuation() {
                    continue;
                }
                let start = origin + usize::from(col);
                if cell.has_contents() {
                    let end = start + usize::from(cell.is_wide());
                    for ch in cell.contents().chars().flat_map(char::to_lowercase) {
                        self.character(ch, start, end);
                    }
                } else {
                    self.character(' ', start, start);
                }
            }
        }
        if !screen.row_wrapped(row) {
            self.matched = 0;
        }
        self.next += 1;
    }

    /// Return the viewport to its original offset before yielding to GPUI.
    fn step(&mut self, screen: &mut vt100::Screen) -> bool {
        if self.needle.is_empty() {
            return true;
        }
        let previous = screen.scrollback();
        let (rows, cols) = screen.size();
        let history = self.result.history;
        let total = history + usize::from(rows);
        let limit = (self.next + CELLS_PER_STEP / usize::from(cols)).min(total);
        while self.next < limit {
            screen.set_scrollback(history.saturating_sub(self.next));
            let skip = self.next.saturating_sub(history);
            let before = self.next;
            for (row, line) in screen.rows(0, cols).enumerate().skip(skip) {
                self.row(screen, row as u16, &line);
            }
            if before == self.next {
                break;
            }
        }
        screen.set_scrollback(previous);
        self.next >= total
    }
}

pub(super) struct Find {
    _worker: Task<()>,
    pub(super) input: Entity<InputState>,
    query: String,
    result: Results,
    active: usize,
    scan: Option<Scan>,
    dirty: bool,
    initial: bool,
}

impl Find {
    fn label(&self) -> String {
        if self.query.len() > QUERY_LIMIT {
            return "Query too long".into();
        }
        if self.query.is_empty() {
            return String::new();
        }
        if self.dirty || self.scan.is_some() {
            return tr("Searching…").into();
        }
        let total = self.result.matches.len();
        if total == 0 {
            return tr("No matches").into();
        }
        let more = if self.result.limited { "+" } else { "" };
        format!("{} / {total}{more}", self.active + 1)
    }
    fn current(&self, screen: &vt100::Screen) -> Option<(usize, usize)> {
        let hit = self.result.matches.get(self.active)?;
        let (rows, cols) = screen.size();
        let top = self.result.history.saturating_sub(screen.scrollback()) * usize::from(cols);
        let end = top + usize::from(rows) * usize::from(cols);
        (hit.end >= top && hit.start < end)
            .then(|| (hit.start.saturating_sub(top), hit.end.min(end - 1) - top))
    }
    fn reveal(&self, screen: &mut vt100::Screen) {
        if let Some(hit) = self.result.matches.get(self.active) {
            let (height, width) = screen.size();
            let row = hit.start / usize::from(width);
            let top = row.saturating_sub(usize::from(height) / 2);
            screen.set_scrollback(self.result.history.saturating_sub(top));
        }
    }
    pub(super) fn invalidate(&mut self) {
        self.dirty = !self.query.is_empty() && self.query.len() <= QUERY_LIMIT;
        self.scan = None;
        self.result = Results::default();
    }
}

impl TerminalView {
    pub(super) fn found(&self) -> Option<(usize, usize)> {
        self.find.as_ref()?.current(self.parser.screen())
    }
    fn cycle_match(&mut self, previous: bool) {
        let Some(find) = &mut self.find else {
            return;
        };
        let total = find.result.matches.len();
        if total == 0 {
            return;
        }
        find.active = if previous {
            (find.active + total - 1) % total
        } else {
            (find.active + 1) % total
        };
        self.selection = None;
        find.reveal(self.parser.screen_mut());
    }
    fn advance_search(&mut self, cx: &mut Cx) -> bool {
        let Some(find) = self.find.as_mut() else {
            return false;
        };
        if !find.dirty {
            return false;
        }
        let screen = self.parser.screen_mut();
        let scan = find
            .scan
            .get_or_insert_with(|| Scan::new(screen, &find.query));
        if !scan.step(screen) {
            return true;
        }
        find.result = find.scan.take().unwrap().result;
        find.dirty = false;
        let last = find.result.matches.len().saturating_sub(1);
        if find.initial {
            find.active = last;
            find.reveal(screen);
        } else {
            find.active = find.active.min(last);
        }
        find.initial = false;
        cx.notify();
        false
    }
    #[cfg(all(unix, feature = "ui-smoke"))]
    pub(in crate::ui) fn find_status(&self) -> Option<(String, usize)> {
        Some((
            self.find.as_ref()?.label(),
            self.parser.screen().scrollback(),
        ))
    }
}

impl Desktop {
    pub(in crate::ui) fn find_terminal(&mut self, pane: Pane, w: &mut Window, cx: &mut Cx) {
        if let Some(find) = &self.pty(pane).find {
            find.input.update(cx, |s, cx| {
                s.focus(w, cx);
                s.select_all(w, cx);
            });
            return;
        }
        let initial = self
            .pty(pane)
            .selected_text()
            .filter(|v| v.len() <= QUERY_LIMIT && !v.contains('\n'))
            .unwrap_or_default();
        self.pty_mut(pane).selection = None;
        let input = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder(tr("Find in terminal…"))
                .default_value(initial.clone())
        });
        cx.subscribe_in(&input, w, move |s, input, event, _, cx| {
            let Some(find) = s.pty_mut(pane).find.as_mut().filter(|v| v.input == *input) else {
                return;
            };
            match event {
                InputEvent::Change => {
                    find.query = input.read(cx).value().to_string();
                    find.initial = true;
                    find.invalidate();
                }
                InputEvent::PressEnter { shift, .. } => s.pty_mut(pane).cycle_match(*shift),
                _ => return,
            }
            cx.notify();
        })
        .detach();
        input.update(cx, |s, cx| {
            s.focus(w, cx);
            s.select_all(w, cx);
        });
        // The worker is owned by this search bar. Closing the bar or changing
        // tabs drops it. A newly received terminal frame invalidates the scan.
        let worker = cx.spawn(async move |view, cx| {
            let mut delay = 100;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(delay))
                    .await;
                let Ok(busy) = view.update(cx, |s, cx| s.pty_mut(pane).advance_search(cx)) else {
                    break;
                };
                delay = if busy { 4 } else { 100 };
            }
        });
        self.pty_mut(pane).find = Some(Find {
            dirty: !initial.is_empty(),
            input,
            query: initial,
            active: 0,
            scan: None,
            result: Results::default(),
            initial: true,
            _worker: worker,
        });
        cx.notify();
    }

    fn close_terminal_find(&mut self, pane: Pane, w: &mut Window, cx: &mut Cx) {
        self.pty_mut(pane).find = None;
        self.pty(pane).focus.focus(w, cx);
        cx.notify();
    }

    pub(in crate::ui) fn terminal_find_key(
        &mut self,
        key: &str,
        w: &mut Window,
        cx: &mut Cx,
    ) -> bool {
        let pane = if self.split_focused(w, cx) {
            Pane::Split
        } else {
            Pane::Main
        };
        let Some(find) = &self.pty(pane).find else {
            return false;
        };
        if !find.input.read(cx).focus_handle(cx).is_focused(w) {
            return false;
        }
        match key {
            "escape" => self.close_terminal_find(pane, w, cx),
            "up" | "down" => self.pty_mut(pane).cycle_match(key == "up"),
            _ => return false,
        }
        cx.notify();
        true
    }

    pub(super) fn terminal_find_bar(
        &self,
        pane: Pane,
        p: Palette,
        cx: &mut Cx,
    ) -> Option<gpui::Div> {
        let find = self.pty(pane).find.as_ref()?;
        Some(
            row()
                .w_full()
                .flex_shrink_0()
                .h(px(34.))
                .bg(p.raised)
                .text_color(p.sub)
                .px(px(9.))
                .gap(px(4.))
                .child(icon("search", 14.))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(Input::new(&find.input).appearance(false).bordered(false)),
                )
                .child(muted(p, find.label()))
                .child(tool(
                    pane.element("previous-match"),
                    "chevron-up",
                    tr("Previous match"),
                    cx,
                    move |s, _, _| s.pty_mut(pane).cycle_match(true),
                ))
                .child(tool(
                    pane.element("next-match"),
                    "chevron-down",
                    tr("Next match"),
                    cx,
                    move |s, _, _| s.pty_mut(pane).cycle_match(false),
                ))
                .child(tool(
                    pane.element("close-terminal-find"),
                    "x",
                    "Close search",
                    cx,
                    move |s, w, cx| s.close_terminal_find(pane, w, cx),
                )),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn search(screen: &mut vt100::Screen, query: &str) -> Results {
        let offset = screen.scrollback();
        let mut s = Scan::new(screen, query);
        while !s.step(screen) {
            assert_eq!(screen.scrollback(), offset);
        }
        assert_eq!(screen.scrollback(), offset);
        s.result
    }

    #[test]
    fn matches_soft_wraps_wide_glyphs_and_combining_marks_but_not_newlines() {
        let mut parser = vt100::Parser::new(5, 6, 20);
        parser.process("1234界ABC\r\ne\u{301}clair\r\nabc".as_bytes());
        let screen = parser.screen_mut();
        assert_eq!(search(screen, "界ab").matches[0], Hit { start: 4, end: 7 });
        assert_eq!(
            search(screen, "e\u{301}c").matches[0],
            Hit { start: 12, end: 13 }
        );
        assert_eq!(search(screen, "abc").matches.len(), 2);
        assert!(search(screen, "rabc").matches.is_empty());
    }

    #[test]
    fn scanning_large_history_preserves_viewport_and_bounds_results() {
        let mut parser = vt100::Parser::new(9, 74, 4200);
        parser.process(b"only-once\r\n");
        for _ in 0..3997 {
            parser.process(b"ababaX\r\n");
        }
        parser.screen_mut().set_scrollback(123);
        let screen = parser.screen_mut();
        let before = screen.contents();
        let marker = search(screen, "ONCE");
        assert_eq!(marker.matches[0], Hit { start: 5, end: 8 });
        let many = search(screen, "abax");
        assert!(many.limited && many.matches.len() == MATCH_LIMIT);
        assert_eq!(many.matches.back().unwrap().start, 3997 * 74 + 2);
        assert_eq!(screen.contents(), before);
    }
}
