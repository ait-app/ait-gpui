use super::*;
use gpui::{
    Div, Image, ImageFormat, Img, Stateful,
    component::{ActiveTheme, Icon, tooltip::Tooltip},
    img,
};
use std::sync::Arc;

#[derive(Copy, Clone)]
pub(super) struct Palette {
    pub dark: bool,
    pub bg: Hsla,
    pub sidebar: Hsla,
    pub raised: Hsla,
    pub edge: Hsla,
    pub hover: Hsla,
    pub selected: Hsla,
    pub ink: Hsla,
    pub sub: Hsla,
    pub faint: Hsla,
    pub accent: Hsla,
    pub tinted: Hsla,
    pub green: Hsla,
    pub danger: Hsla,
    pub orange: Hsla,
    pub blue: Hsla,
    pub added: Hsla,
    pub removed: Hsla,
}

impl Palette {
    pub fn new(cx: &App) -> Self {
        let dark = cx.theme().is_dark();
        let pair = |light, d| rgb(if dark { d } else { light }).into();
        Self {
            dark,
            bg: pair(0xffffff, 0x19191c),
            sidebar: pair(0xf5f5f6, 0x121214),
            raised: pair(0xfafafb, 0x212124),
            edge: pair(0xe4e4e7, 0x323236),
            hover: pair(0xeaeaec, 0x2a2a2e),
            selected: pair(0xe3e3e6, 0x303036),
            ink: pair(0x1b1b20, 0xeeeeef),
            sub: pair(0x62626e, 0xb0b0ba),
            faint: pair(0x838390, 0x93939d),
            accent: pair(0x1a754c, 0x58c694),
            tinted: pair(0xe5f4ec, 0x16382d),
            green: pair(0x1c754c, 0x207b54),
            danger: pair(0xbe3e42, 0xff868b),
            orange: pair(0xad6106, 0xe8a750),
            blue: pair(0x386ecc, 0x7bacfa),
            added: pair(0xe8f7ed, 0x153225),
            removed: pair(0xffeded, 0x412327),
        }
    }
    pub fn state(&self, status: &str) -> Hsla {
        match status {
            "running" | "initializing" | "working" => self.blue,
            "error" | "failed" => self.danger,
            "needs_input" | "permission" | "needs-input" => self.orange,
            "attention" | "finished" | "ready" => self.accent,
            _ => self.faint.opacity(0.6),
        }
    }
}

pub(super) fn row() -> Div {
    div().flex().flex_row().items_center().min_w_0()
}
pub(super) fn col() -> Div {
    div().flex().flex_col().min_h_0().min_w_0()
}
pub(super) fn spacer() -> Div {
    div().flex_1().min_w_0()
}
pub(super) fn rule(p: Palette) -> Div {
    div().h_px().w_full().flex_shrink_0().bg(p.edge)
}
pub(super) fn dot(color: Hsla) -> Div {
    div().size(px(7.)).rounded_full().bg(color).flex_shrink_0()
}
pub(super) fn icon(name: &str, size: f32) -> Icon {
    let path = format!("icons/{name}.svg");
    #[cfg(feature = "ui-smoke")]
    assert!(
        matches!(
            gpui::AssetSource::load(&gpui::assets::AllAssets, &path),
            Ok(Some(_))
        ),
        "missing interface icon {path}"
    );
    Icon::default().path(path).flex_shrink_0().size(px(size))
}
pub(super) fn brand(p: Palette, width: f32) -> Img {
    let bytes: &[u8] = if p.dark {
        include_bytes!("../../assets/ait-mark-dark.svg")
    } else {
        include_bytes!("../../assets/ait-mark.svg")
    };
    img(Arc::new(Image::from_bytes(
        ImageFormat::Svg,
        bytes.to_vec(),
    )))
    .w(px(width))
    .h(px(width * 464. / 660.))
    .flex_shrink_0()
}

pub(super) fn title(label: impl Into<SharedString>) -> Div {
    div()
        .font_weight(FontWeight::SEMIBOLD)
        .truncate()
        .child(label.into())
}
pub(super) fn line(label: impl Into<SharedString>) -> Div {
    div().min_w_0().truncate().child(label.into())
}
pub(super) fn muted(p: Palette, label: impl Into<SharedString>) -> Div {
    line(label).text_size(px(12.)).text_color(p.sub)
}

pub(super) type Control = gpui::base::ObservedElement<Stateful<Div>>;

/// Button text is drawn separately in GPUI. Every control must supply an
/// accessible name, including buttons composed from text and icons.
pub(super) fn clickable(
    id: impl Into<ElementId>,
    accessible_name: impl Into<SharedString>,
    cx: &Context<Desktop>,
    action: impl Fn(&mut Desktop, &mut Window, &mut Context<Desktop>) + 'static,
) -> Control {
    row()
        .id(id)
        .test_support()
        .role(gpui::Role::Button)
        .aria_label(accessible_name)
        .cursor_pointer()
        .rounded(px(6.))
        .on_click(cx.listener(move |view, _, window, cx| {
            cx.stop_propagation();
            action(view, window, cx);
            cx.notify();
        }))
}

pub(super) fn tool(
    id: impl Into<ElementId>,
    name: &str,
    hint: impl Into<SharedString>,
    cx: &Context<Desktop>,
    action: impl Fn(&mut Desktop, &mut Window, &mut Context<Desktop>) + 'static,
) -> Control {
    let p = Palette::new(cx);
    let hint = hint.into();
    clickable(id, hint.clone(), cx, action)
        // Title-bar controls are children of the draggable header.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .size(px(28.))
        .justify_center()
        .flex_shrink_0()
        .text_color(p.sub)
        .hover(move |s| s.bg(p.hover).text_color(p.ink))
        .child(icon(name, 15.))
        .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
}

pub(super) fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    cx: &Context<Desktop>,
    action: impl Fn(&mut Desktop, &mut Window, &mut Context<Desktop>) + 'static,
) -> Control {
    let p = Palette::new(cx);
    let label = label.into();
    clickable(id, label.clone(), cx, action)
        .justify_center()
        .px(px(11.))
        .h(px(31.))
        .flex_shrink_0()
        .gap(px(6.))
        .border_1()
        .border_color(p.edge)
        .bg(p.bg)
        .text_color(p.ink)
        .text_size(px(13.))
        .font_weight(FontWeight::MEDIUM)
        .hover(move |s| s.bg(p.hover))
        .child(label)
}

pub(super) fn primary(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    cx: &Context<Desktop>,
    action: impl Fn(&mut Desktop, &mut Window, &mut Context<Desktop>) + 'static,
) -> Control {
    action_button(id, label, false, cx, action)
}

pub(super) fn action_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    danger: bool,
    cx: &Context<Desktop>,
    action: impl Fn(&mut Desktop, &mut Window, &mut Context<Desktop>) + 'static,
) -> Control {
    let color = if danger {
        rgb(0xc34449).into()
    } else {
        Palette::new(cx).green
    };
    let label = label.into();
    clickable(id, label.clone(), cx, action)
        .justify_center()
        .px(px(14.))
        .h(px(33.))
        .flex_shrink_0()
        .gap(px(6.))
        .bg(color)
        .text_color(rgb(0xffffff))
        .text_size(px(13.))
        .font_weight(FontWeight::SEMIBOLD)
        .hover(move |s| s.bg(color.opacity(0.86)))
        .child(label)
}

pub(super) fn empty(
    p: Palette,
    symbol: &str,
    heading: &str,
    description: impl Into<SharedString>,
) -> Div {
    col()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .w_full()
        .flex_1()
        .p(px(22.))
        .text_center()
        .child(icon(symbol, 23.).text_color(p.faint))
        .child(title(heading.to_string()).text_size(px(14.)))
        .child(
            div()
                .max_w(px(380.))
                .text_color(p.sub)
                .text_size(px(13.))
                .child(description.into()),
        )
}

pub(super) fn code_font() -> &'static str {
    if cfg!(target_os = "macos") {
        "Menlo"
    } else if cfg!(windows) {
        "Consolas"
    } else {
        "DejaVu Sans Mono"
    }
}

pub(super) fn shortcut(name: &str) -> String {
    if cfg!(target_os = "macos") {
        name.replace("Mod+", "⌘").replace("Shift+", "⇧")
    } else {
        name.replace("Mod+", "Ctrl+")
    }
}

pub(super) fn rich_text(id: impl Into<ElementId>, body: &str) -> TextView {
    TextView::markdown(id, math::normalize(body).into_owned())
        .markdown_extensions(math::extensions())
        .selectable(true)
        .scrollable(false)
        // Transcripts may contain URLs from arbitrary tools. Only an explicit
        // link click should contact a web server.
        .image_source(|_| gpui::ImageSource::from(String::from("icons/image.svg")))
        .on_link_click(|url, _, _, cx| {
            if let Some(address) = crate::model::web_address(url) {
                cx.open_url(&address);
            }
        })
}
