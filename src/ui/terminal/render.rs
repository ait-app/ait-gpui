use super::*;
use gpui::{
    ElementInputHandler, FontStyle, TextAlign, TextRun, UnderlineStyle,
    component::input::{Copy, Paste, SelectAll},
    fill, font,
};

const INSET: f32 = 10.;
const STATUS_HEIGHT: f32 = 34.;

type Grid = (u16, u16);

/// Measure the area even while a conversation or file is visible. Shells
/// can write their startup text before the terminal tab's first layout.
#[derive(Default)]
pub(in crate::ui) struct LaunchGrids {
    main: Rc<Cell<Option<Grid>>>,
    split: Rc<Cell<Option<Grid>>>,
}

impl LaunchGrids {
    pub(super) fn get(&self, pane: Pane) -> Option<Grid> {
        match pane {
            Pane::Main => self.main.get(),
            Pane::Split => self.split.get(),
        }
    }

    pub(in crate::ui) fn measure(
        &self,
        right: Option<f32>,
        bottom: f32,
        font_size: Pixels,
    ) -> AnyElement {
        let main = self.main.clone();
        let split = self.split.clone();
        canvas(
            move |bounds, w, cx| {
                let family = Theme::global(cx).mono_font_family.clone();
                let (cell_w, cell_h, _) = cell_metrics(w, family, font_size);
                let grid = |mut area: Bounds<Pixels>| {
                    area.size.width -= px(2. * INSET);
                    area.size.height -= px(2. * INSET + STATUS_HEIGHT);
                    (area.size.width > px(0.) && area.size.height > px(0.)).then(|| {
                        Geometry {
                            bounds: area,
                            cell_w,
                            cell_h,
                        }
                        .grid()
                    })
                };
                main.set(grid(bounds));
                let mut other = bounds;
                if let Some(width) = right {
                    other.size.width = px(width);
                } else {
                    other.size.height = px(bottom);
                }
                split.set(grid(other));
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
        .into_any_element()
    }
}

fn cell_metrics(window: &Window, family: SharedString, font_size: Pixels) -> (f32, f32, bool) {
    let sys = window.text_system();
    let id = sys.resolve_font(&font(family));
    let width = |ch| {
        sys.advance(id, font_size, ch)
            .map_or(8., |s| f32::from(s.width))
    };
    let cell_w = width('M').max(1.);
    let cell_h = (f32::from(font_size) * 1.4).ceil();
    // With a proportional fallback, place each glyph at its own VT column.
    (cell_w, cell_h, (cell_w - width('i')).abs() < 0.05)
}

fn color(color: vt100::Color, default: u32, colors: Colors) -> u32 {
    match color {
        vt100::Color::Default => default,
        vt100::Color::Rgb(r, g, b) => (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b),
        vt100::Color::Idx(i) if i < 16 => colors.indexed(i),
        vt100::Color::Idx(i) if i >= 232 => u32::from(8 + (i - 232) * 10) * 0x010101,
        vt100::Color::Idx(i) => {
            let index = u32::from(i) - 16;
            let ch = |n: u32| if n == 0 { 0 } else { 55 + n * 40 };
            ch(index / 36) * 0x10000 + ch(index / 6 % 6) * 0x100 + ch(index % 6)
        }
    }
}

#[derive(Copy, Clone, PartialEq, Eq)]
struct PaintStyle {
    fg: u32,
    bg: u32,
    dim: bool,
    bold: bool,
    italic: bool,
    underline: bool,
}

impl PaintStyle {
    fn from_cell(cell: &vt100::Cell, selected: bool, colors: Colors) -> Self {
        let mut fg = color(cell.fgcolor(), colors.foreground(), colors);
        let mut bg = color(cell.bgcolor(), colors.background(), colors);
        if cell.inverse() {
            std::mem::swap(&mut fg, &mut bg);
        }
        if selected {
            bg = colors.selection();
        }
        Self {
            fg,
            bg,
            bold: cell.bold(),
            italic: cell.italic(),
            dim: cell.dim(),
            underline: cell.underline(),
        }
    }
    fn run(&self, len: usize, family: SharedString) -> TextRun {
        let mut font = font(family);
        if self.bold {
            font.weight = FontWeight::BOLD;
        }
        if self.italic {
            font.style = FontStyle::Italic;
        }
        let ink: Hsla = rgb(self.fg).into();
        TextRun {
            len,
            font,
            color: if self.dim { ink.opacity(0.58) } else { ink },
            background_color: None,
            underline: self.underline.then_some(UnderlineStyle {
                thickness: px(1.),
                ..Default::default()
            }),
            strikethrough: None,
        }
    }
}

struct Span {
    row: u16,
    col: u16,
    cells: u16,
    style: PaintStyle,
    text: String,
}
impl TerminalView {
    // Shape contiguous ASCII in a single run. Wide glyphs and combining
    // clusters start at their VT cell rather than relying on fallback font metrics.
    fn spans(&self, colors: Colors, fixed_width: bool) -> Vec<Span> {
        let screen = self.parser.screen();
        let (rows, cols) = screen.size();
        let mut spans: Vec<Span> = Vec::new();
        let found = self.found();
        for row in 0..rows {
            let mut contiguous = false;
            for col in 0..cols {
                let Some(cell) = screen.cell(row, col) else {
                    continue;
                };
                if cell.is_wide_continuation() {
                    continue;
                }
                let index = usize::from(row) * usize::from(cols) + usize::from(col);
                let selected = self
                    .selection
                    .is_some_and(|(a, b)| index >= a.min(b) && index <= a.max(b));
                let mut style = PaintStyle::from_cell(cell, selected, colors);
                if !selected && found.is_some_and(|(a, b)| (a..=b).contains(&index)) {
                    style.bg = 0xeabd59;
                    style.fg = 0x25211d;
                    style.dim = false;
                }
                let text = if cell.has_contents() {
                    cell.contents()
                } else {
                    " "
                };
                if text == " " && style.bg == colors.background() && !style.underline {
                    contiguous = false;
                    continue;
                }
                let ascii = fixed_width && text.len() == 1 && text.is_ascii() && !cell.is_wide();
                if ascii
                    && contiguous
                    && let Some(span) = spans.last_mut()
                    && span.style == style
                {
                    span.text.push_str(text);
                    span.cells += 1;
                } else {
                    spans.push(Span {
                        row,
                        col,
                        cells: if cell.is_wide() { 2 } else { 1 },
                        style,
                        text: text.to_owned(),
                    });
                }
                contiguous = ascii;
            }
        }
        spans
    }
}

impl Desktop {
    pub(in crate::ui) fn terminal_view(
        &self,
        pane: Pane,
        window: &mut Window,
        cx: &mut Cx,
    ) -> AnyElement {
        let p = Palette::new(cx);
        let colors = Colors { dark: p.dark };
        let terminal = self.pty(pane);
        let focused = terminal.focus.is_focused(window);
        let font_size = px(self.services.prefs.borrow().code_size);
        let family = Theme::global(cx).mono_font_family.clone();
        let (cell_w, cell_h, fixed_width) = cell_metrics(window, family.clone(), font_size);
        let focus = terminal.focus.clone();
        let screen = terminal.parser.screen();
        let (rows, cols) = screen.size();
        let (r, c) = screen.cursor_position();
        let show_cursor = focused && !screen.hide_cursor() && screen.scrollback() == 0;
        let marked = terminal.marked.replace(['\n', '\r'], " ");
        let geom = terminal.geometry.clone();
        let measured = terminal.measured;
        let spans = terminal.spans(colors, fixed_width);
        let target = self.terminal_id(pane).map(str::to_owned);
        let view = cx.entity();
        let weak = cx.weak_entity();
        let surface = canvas(
            move |bounds, w, _| {
                let grid = Geometry {
                    bounds,
                    cell_w,
                    cell_h,
                };
                geom.set(grid);
                let size = grid.grid();
                if size != measured {
                    w.on_next_frame(move |w, cx| {
                        let _ = weak.update(cx, |s, cx| {
                            if s.terminal_id(pane) == target.as_deref()
                                && s.page == Page::Workspace
                                && s.pty(pane).measured != size
                            {
                                s.pty_mut(pane).measured = size;
                                if w.is_window_active() {
                                    s.fit_terminal(pane, false);
                                }
                                cx.notify();
                            }
                        });
                    });
                }
                grid
            },
            move |bounds, grid, w, cx| {
                w.handle_input(&focus, ElementInputHandler::new(bounds, view), cx);
                for span in spans {
                    let origin = grid.point(span.row, span.col);
                    if span.style.bg != colors.background() {
                        w.paint_quad(fill(
                            Bounds::new(
                                origin,
                                size(px(cell_w * f32::from(span.cells)), px(cell_h)),
                            ),
                            rgb(span.style.bg),
                        ));
                    }
                    let run = span.style.run(span.text.len(), family.clone());
                    let line =
                        w.text_system()
                            .shape_line(span.text.into(), font_size, &[run], None);
                    let _ = line.paint(origin, px(cell_h), TextAlign::Left, None, w, cx);
                }
                if show_cursor {
                    let point = grid.point(r, c.min(cols - 1));
                    if !marked.is_empty() {
                        let run = TextRun {
                            len: marked.len(),
                            font: font(family),
                            color: rgb(colors.foreground()).into(),
                            background_color: None,
                            underline: Some(UnderlineStyle {
                                thickness: px(1.),
                                ..Default::default()
                            }),
                            strikethrough: None,
                        };
                        let line =
                            w.text_system()
                                .shape_line(marked.into(), font_size, &[run], None);
                        w.paint_quad(fill(
                            Bounds::new(point, size(line.width(), px(cell_h))),
                            rgb(colors.selection()),
                        ));
                        let _ = line.paint(point, px(cell_h), TextAlign::Left, None, w, cx);
                    } else {
                        w.paint_quad(fill(
                            Bounds::new(point, size(px(2.), px(cell_h))),
                            rgb(colors.foreground()),
                        ));
                    }
                }
            },
        )
        .size_full();
        let label = if terminal.exited {
            "Process exited".to_string()
        } else if terminal.slot.is_none() {
            tr("Connecting…").into()
        } else if screen.scrollback() > 0 {
            format!("{} lines above", screen.scrollback())
        } else {
            format!("{cols} × {rows}")
        };
        col()
            .w_full()
            .flex_1()
            .bg(rgb(colors.background()))
            .overflow_hidden()
            .child(
                col()
                    .id(pane.element("pty"))
                    .test_support()
                    .key_context("AitTerminal")
                    .track_focus(&terminal.focus)
                    .p(px(INSET))
                    .flex_1()
                    .w_full()
                    .cursor_text()
                    .overflow_hidden()
                    .on_key_down(cx.listener(move |s, e, w, cx| s.terminal_key(pane, e, w, cx)))
                    .on_action(
                        cx.listener(move |s, _: &Paste, w, cx| s.paste_terminal(pane, w, cx)),
                    )
                    .on_action(cx.listener(move |s, _: &Copy, _, cx| s.copy_terminal(pane, cx)))
                    .on_action(
                        cx.listener(move |s, _: &SelectAll, _, cx| s.select_terminal(pane, cx)),
                    )
                    .on_scroll(cx.listener(move |s, e, w, cx| s.terminal_scroll(pane, e, w, cx)))
                    .map(|mut surface| {
                        for button in [MouseButton::Left, MouseButton::Middle, MouseButton::Right] {
                            surface = surface
                                .on_mouse_down(
                                    button,
                                    cx.listener(move |s, e, w, cx| {
                                        s.terminal_press(pane, e, w, cx)
                                    }),
                                )
                                .on_mouse_up(
                                    button,
                                    cx.listener(move |s, e, w, cx| {
                                        s.terminal_release(pane, e, w, cx)
                                    }),
                                )
                                .on_mouse_up_out(
                                    button,
                                    cx.listener(move |s, e, w, cx| {
                                        s.terminal_release(pane, e, w, cx)
                                    }),
                                );
                        }
                        surface
                    })
                    .on_mouse_move(cx.listener(move |s, e, w, cx| s.terminal_drag(pane, e, w, cx)))
                    .child(surface),
            )
            .child(self.terminal_find_bar(pane, p, cx).unwrap_or_else(|| {
                row()
                    .w_full()
                    .flex_shrink_0()
                    .h(px(STATUS_HEIGHT))
                    .px(px(10.))
                    .bg(p.raised)
                    .text_color(p.sub)
                    .gap(px(6.))
                    .child(icon("terminal", 14.).text_color(if focused { p.accent } else { p.sub }))
                    .when(pane == Pane::Split, |s| {
                        let name = self
                            .split_id()
                            .and_then(|id| self.view()?.terminals.iter().find(|t| t.id == id))
                            .map(|t| t.name().to_owned())
                            .unwrap_or_else(|| tr("Terminal").to_string());
                        s.child(line(name).max_w(px(140.)).text_size(px(12.)))
                    })
                    .child(muted(p, label))
                    .when(
                        screen.mouse_protocol_mode() != vt100::MouseProtocolMode::None
                            && self.drives_pane(pane),
                        |s| s.child(muted(p, "Shift + drag to select")),
                    )
                    .when(!self.drives_pane(pane), |s| {
                        s.child(muted(p, tr("Read-only")))
                    })
                    .child(spacer())
                    .when(screen.scrollback() > 0, |s| {
                        s.child(tool(
                            pane.element("terminal-bottom"),
                            "arrow-down",
                            tr("Scroll to bottom"),
                            cx,
                            move |s, _, _| s.pty_mut(pane).scroll(isize::MIN),
                        ))
                    })
                    .when(!terminal.exited && self.drives_pane(pane), |s| {
                        s.child(tool(
                            pane.element("terminal-resize"),
                            "maximize",
                            "Fit to window",
                            cx,
                            move |s, _, _| s.fit_terminal(pane, true),
                        ))
                    })
                    .child(tool(
                        pane.element("terminal-find"),
                        "search",
                        tr("Find in terminal"),
                        cx,
                        move |s, w, cx| s.find_terminal(pane, w, cx),
                    ))
                    .child(tool(
                        pane.element("terminal-copy"),
                        "copy",
                        "Copy selection or screen",
                        cx,
                        move |s, _, cx| s.copy_terminal(pane, cx),
                    ))
                    .when(pane == Pane::Main, |s| {
                        s.when(self.split_id().is_none(), |s| {
                            s.child(tool(
                                "terminal-split",
                                "panel-bottom",
                                tr("Split pane down"),
                                cx,
                                |s, w, cx| s.arrange_split(false, w, cx),
                            ))
                        })
                        .child(tool(
                            "terminal-new",
                            "plus",
                            tr("New terminal"),
                            cx,
                            Self::new_terminal,
                        ))
                    })
                    .when(pane == Pane::Split, |s| {
                        s.child(tool(
                            "split-close",
                            "x",
                            tr("Close split pane"),
                            cx,
                            Self::close_split,
                        ))
                    })
                    .child(tool(
                        pane.element("terminal-options"),
                        "ellipsis",
                        "Terminal options",
                        cx,
                        move |s, w, cx| s.terminal_menu(pane, w, cx),
                    ))
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn handles_all_ansi_palette_indices() {
        assert_eq!(color(vt100::Color::Idx(16), 0, Colors::default()), 0);
        assert_eq!(
            color(vt100::Color::Idx(231), 0, Colors::default()),
            0xffffff
        );
        assert_eq!(
            color(vt100::Color::Idx(255), 0, Colors::default()),
            0xeeeeee
        );
        assert_eq!(
            color(vt100::Color::Rgb(0, 128, 240), 0, Colors::default()),
            0x0080f0
        );
    }
}
