//! Markdown extensions for local vector equations. The source stays in the
//! message and on the clipboard. No TeX installation, web fonts or network.
use super::*;
use gpui::{
    Image, ImageFormat,
    component::text::{
        InlineElement, InlineRenderContext, MarkdownExtensions, MarkdownNode, MarkdownParseContext,
        MarkdownPlugin,
    },
    img,
};
use latex_rust::{Dim, MathFont, MathStyle, ParseOptions, SvgOptions};
use markdown::mdast::Node;
use std::sync::{Arc, LazyLock, OnceLock};

mod delimiters;
pub(super) use delimiters::normalize;

struct Formula {
    width: f32,
    height: f32,
    baseline: f32,
    light: Arc<Image>,
    dark: Arc<Image>,
}

impl Formula {
    fn create(source: &str, display: bool) -> Option<Self> {
        static FONT: LazyLock<Option<MathFont>> = LazyLock::new(|| MathFont::stix_two_math().ok());
        if source.is_empty() || source.len() > 2048 {
            return None;
        }
        let font = FONT.as_ref()?;
        let (node, _) =
            latex_rust::parse_with_options(source, &ParseOptions::new().with_max_depth(32)).ok()?;
        let style = if display {
            MathStyle::Display
        } else {
            MathStyle::Text
        };
        let layout = latex_rust::layout_with_max_depth(&node, font, style, 48).ok()?;
        // Render at 40 pixels per em for high-DPI displays. Dimensions on the
        // GPUI side are multiples of the surrounding type size.
        let options = SvgOptions {
            font_size_pt: Dim::from_i64(30),
            display,
            ..Default::default()
        };
        let image = latex_rust::render_svg_with_metrics(&layout, font, &options).ok()?;
        let em = |d: &Dim| f32::from_bits(d.to_ieee32_bits()) / 30.0;
        let (width, height, baseline) = (
            em(&image.width_pt),
            em(&image.height_pt),
            em(&image.baseline_pt),
        );
        if !(0.01..=75.).contains(&width)
            || !(0.01..=22.).contains(&height)
            || !baseline.is_finite()
            || width * height > 540.
            || image.svg.len() > 512 * 1024
        {
            return None;
        }
        let colored = |ink: &str| {
            Arc::new(Image::from_bytes(
                ImageFormat::Svg,
                image.svg.replace("#000000", ink).into_bytes(),
            ))
        };
        Some(Self {
            width,
            height,
            baseline: baseline.clamp(0., height),
            light: colored("#1d2025"),
            dark: colored("#ececef"),
        })
    }
    fn image(&self, cx: &App) -> Arc<Image> {
        if Palette::new(cx).dark {
            self.dark.clone()
        } else {
            self.light.clone()
        }
    }
}

// A document parser may probe an inline extension more than once. Only
// typeset the nodes retained for display, and reuse them across frames.
struct Equation {
    source: String,
    display: bool,
    cached: OnceLock<Option<Formula>>,
}
impl Equation {
    fn get(&self) -> Option<&Formula> {
        self.cached
            .get_or_init(|| {
                let rendered =
                    std::panic::catch_unwind(|| Formula::create(&self.source, self.display))
                        .ok()
                        .flatten();
                #[cfg(feature = "ui-smoke")]
                if rendered.is_some() {
                    RENDERED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                rendered
            })
            .as_ref()
    }
}
#[cfg(feature = "ui-smoke")]
pub(super) static RENDERED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

struct MathPlugin {
    block: bool,
}
impl MarkdownPlugin for MathPlugin {
    fn is_block(&self) -> bool {
        self.block
    }
    fn name(&self) -> &str {
        if self.block {
            "ait-equation"
        } else {
            "ait-inline-math"
        }
    }
    fn parse(&self, node: &Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let (math, display) = match node {
            Node::InlineMath(item) if !self.block => (
                &item.value,
                cx.node_source(node).is_some_and(|s| s.starts_with("$$")),
            ),
            Node::Math(item) if self.block => (&item.value, true),
            _ => return None,
        };
        let source = cx.node_source(node)?;
        if math.trim().is_empty() || source.len() > 2056 {
            return None;
        }
        let equation = Equation {
            source: math.trim().to_owned(),
            display,
            cached: OnceLock::new(),
        };
        Some(
            MarkdownNode::new(self.name().to_string(), equation)
                .text(source.to_owned())
                .markdown(source.to_owned())
                .accessibility_label(math.clone()),
        )
    }

    fn render_inline(
        &self,
        node: &MarkdownNode,
        ctx: &InlineRenderContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Option<InlineElement> {
        let formula = node.data::<Equation>()?.get()?;
        let unit = ctx.font_size() * 1.08;
        if unit * formula.width > px(460.) {
            return None;
        }
        Some(
            InlineElement::new(
                img(formula.image(cx))
                    .w(unit * formula.width)
                    .h(unit * formula.height),
            )
            .with_baseline(unit * formula.baseline),
        )
    }
    fn render(&self, node: &MarkdownNode, w: &mut Window, cx: &mut App) -> impl IntoElement {
        let Some(formula) = node.data::<Equation>().and_then(Equation::get) else {
            return div().child(node.as_text().to_owned()).into_any_element();
        };
        let size = w.text_style().font_size.to_pixels(w.rem_size());
        let width = (size * 1.24 * formula.width).min(px(900.));
        let height = width * (formula.height / formula.width);
        div()
            .w_full()
            .py(px(8.))
            .flex()
            .justify_center()
            .child(
                img(formula.image(cx))
                    .w(width)
                    .h(height)
                    .max_w_full()
                    .object_fit(gpui::ObjectFit::Contain),
            )
            .into_any_element()
    }
}

pub(super) fn extensions() -> MarkdownExtensions {
    MarkdownExtensions::default()
        .raw_html(false)
        .plugin(MathPlugin { block: true })
        .plugin(MathPlugin { block: false })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn typeset_inline_and_display_math_with_theme_and_baseline() {
        for (src, display) in [
            (r"E=mc^2", false),
            (r"\frac{1}{\sqrt{2\pi}}", true),
            (r"\sum_{i=1}^n i", true),
        ] {
            let formula = Formula::create(src, display).unwrap();
            assert!(
                formula.width > 0.
                    && formula.height > 0.
                    && formula.baseline > 0.
                    && formula.baseline <= formula.height
            );
            assert_ne!(formula.dark.id(), formula.light.id());
            assert!(
                std::str::from_utf8(formula.light.bytes())
                    .unwrap()
                    .contains("<path")
            );
        }
    }
    #[test]
    fn fail_back_to_source_on_unknown_or_costly_equations() {
        assert!(Formula::create(r"\unsupportedcommand{x}", false).is_none());
        assert!(Formula::create(&"x".repeat(2049), false).is_none());
        assert!(Formula::create(&format!("{}a{}", "{".repeat(65), "}".repeat(65)), true).is_none());
    }
}
