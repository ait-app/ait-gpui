//! A small static HTML page uses native text and URL hit targets. Large
//! responses and search use the virtualized, read-only editor instead.
use super::*;
use gpui::{HighlightStyle, InteractiveText, StyledText, component::tooltip::Tooltip};

pub(super) fn readable(view: &str) -> bool {
    view.len() <= 64 * 1024 && view.lines().take(401).count() <= 400
}

impl Desktop {
    pub(super) fn reading_view(
        &self,
        key: gpui::EntityId,
        doc: &content::Document,
        body: &str,
        p: Palette,
        cx: &mut Cx,
    ) -> AnyElement {
        let base = self.services.prefs.borrow().font_size;
        let mut offset = 0;
        let mut blocks = col().gap(px(12.)).w_full().flex_shrink_0().max_w(px(self
            .services
            .prefs
            .borrow()
            .content_width));
        let tab = self.tab().clone();
        let current = self
            .browser()
            .map(|b| b.current.clone())
            .unwrap_or_default();
        for (number, text) in body.split('\n').enumerate() {
            let start = offset;
            let end = start + text.len();
            offset = end + 1;
            if text.trim().is_empty() {
                continue;
            }
            let heading = doc.layout.headings.get(&start).copied();
            let font = base
                + match heading {
                    Some(1) => 11.,
                    Some(2) => 7.,
                    Some(_) => 3.,
                    None => 0.,
                };
            let mut row = div()
                .id(("reading-block", number))
                .test_support()
                .w_full()
                .flex_shrink_0()
                .text_size(px(font))
                .line_height(px(font * 1.52))
                .text_color(p.ink)
                .when(heading.is_some(), |v| v.font_weight(FontWeight::SEMIBOLD))
                .when(heading.is_some() && number != 0, |v| v.mt(px(6.)));
            let mut ranges = Vec::new();
            let mut targets = Vec::new();
            for (span, i) in &doc.layout.anchors {
                let first = start.max(span.start);
                let last = end.min(span.end);
                if first < last {
                    ranges.push(first - start..last - start);
                    targets.push(doc.links[*i].1.clone());
                }
            }
            if ranges.is_empty() {
                row = row.child(text.to_owned());
            } else {
                let styled = StyledText::new(text.to_owned()).with_highlights(
                    ranges.iter().cloned().map(|span| {
                        (
                            span,
                            HighlightStyle {
                                color: Some(p.blue),
                                underline: Some(gpui::UnderlineStyle {
                                    thickness: px(1.),
                                    color: Some(p.blue.opacity(0.45)),
                                    wavy: false,
                                }),
                                ..Default::default()
                            },
                        )
                    }),
                );
                let entity = cx.entity().downgrade();
                let expected = tab.clone();
                let address = current.clone();
                let labels = targets.clone();
                let hints = ranges.clone();
                row = row.child(
                    InteractiveText::new(("preview-line", number), styled)
                        .tooltip(move |byte, w, cx| {
                            let i = hints.iter().position(|r| r.contains(&byte))?;
                            Some(Tooltip::new(label(&labels[i], 150)).build(w, cx))
                        })
                        .on_click(ranges, move |i, w, cx| {
                            let _ = entity.update(cx, |s, wcx| {
                                if s.tab() == &expected
                                    && s.browser().is_some_and(|b| b.current == address)
                                {
                                    s.navigate(&targets[i], w, wcx);
                                }
                            });
                        }),
                );
            }
            blocks = blocks.child(row);
        }
        col()
            .id(("static-preview", key))
            .size_full()
            .overflow_y_scroll()
            .items_center()
            .p(px(26.))
            .child(blocks)
            .into_any_element()
    }
}
