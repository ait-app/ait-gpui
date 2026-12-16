//! Keep selection separate from review comments. Find searches the literal
//! patch text, including removed lines, without loading the working file.
use super::*;
use gpui::{ScrollStrategy, UniformListScrollHandle};

#[derive(Default)]
pub(in crate::ui) struct DiffNavigation {
    pub(super) scroll: UniformListScrollHandle,
    pub(super) selected: Option<usize>,
    query: String,
    hits: Vec<usize>,
}
impl DiffNavigation {
    fn select(&mut self, index: usize) {
        self.selected = Some(index);
        self.scroll
            .scroll_to_item_strict(index, ScrollStrategy::Center);
    }

    fn find(&mut self, change: &Change, query: String) -> Result<(), String> {
        if query.is_empty() || query.len() > 1024 || query.contains(['\r', '\n']) {
            return Err("Enter one line of text, up to 1 KiB.".into());
        }
        let pattern = regex::RegexBuilder::new(&regex::escape(&query))
            .case_insensitive(true)
            .build()
            .map_err(|_| "Use a shorter search term.")?;
        let hits = change
            .lines
            .iter()
            .enumerate()
            .filter_map(|(i, line)| pattern.is_match(line.source()).then_some(i))
            .collect::<Vec<_>>();
        let previous = self.selected.filter(|_| self.query == query);
        self.query = query;
        self.hits = hits;
        self.selected = None;
        if let Some(index) = previous.filter(|i| self.hits.binary_search(i).is_ok()) {
            self.selected = Some(index);
        } else if let Some(&first) = self.hits.first() {
            self.select(first);
        }
        Ok(())
    }

    pub(super) fn changed(&mut self, change: &Change) {
        if self.query.is_empty() {
            self.selected = None;
        } else if self.find(change, self.query.clone()).is_err() {
            self.clear();
        }
    }

    fn clear(&mut self) {
        self.query.clear();
        self.selected = None;
        self.hits.clear();
    }

    fn step(&mut self, change: &Change, previous: bool) {
        let rows = if self.query.is_empty() {
            &change.hunk_rows
        } else {
            &self.hits
        };
        if rows.is_empty() {
            return;
        }
        let index = match (
            self.selected.and_then(|i| rows.binary_search(&i).ok()),
            previous,
        ) {
            (None, false) => 0,
            (None, true) => rows.len() - 1,
            (Some(n), false) => (n + 1) % rows.len(),
            (Some(n), true) => (n + rows.len() - 1) % rows.len(),
        };
        self.select(rows[index]);
    }

    pub(super) fn source_location(&self, change: &Change) -> Option<SourceLocation> {
        let index = self.selected?;
        let row = change.lines.get(index)?;
        let num = row.after.or_else(|| {
            if row.kind != Edit::Header {
                return None;
            }
            change.lines[index + 1..]
                .iter()
                .take_while(|r| r.kind != Edit::Header)
                .find_map(|r| r.after)
        })?;
        Some(SourceLocation {
            line: u32::try_from(num).ok()?,
            column: 1,
            end_line: None,
        })
    }

    fn counter(&self) -> String {
        let Some(n) = self.selected.and_then(|i| self.hits.binary_search(&i).ok()) else {
            return tr("No matches").to_string();
        };
        format!("{} of {}", n + 1, self.hits.len())
    }
}

impl Desktop {
    fn update_diff_nav<R>(
        &mut self,
        f: impl FnOnce(&mut DiffNavigation, &Change) -> R,
    ) -> Option<R> {
        let Tab::Changes(path) = self.tab().clone() else {
            return None;
        };
        let view = self.view_mut();
        let change = view.diff.iter().find(|d| d.path == path)?;
        Some(f(view.diff_nav.entry(path).or_default(), change))
    }
    pub(in crate::ui) fn find_diff(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(query) = self.update_diff_nav(|nav, _| nav.query.clone()) else {
            return;
        };
        let tab = self.tab().clone();
        let workspace = self.workspace.clone();
        self.form(
            "Find in changes",
            "Search added, removed and unchanged lines in the visible patch.",
            tr("Find"),
            vec![Field::new("Search text", "Text or phrase").value(query)],
            w,
            cx,
            move |s, v, _, cx| {
                if s.tab() != &tab || s.workspace != workspace {
                    return Err("The active file changed.".into());
                }
                s.update_diff_nav(|nav, change| nav.find(change, v[0].clone()))
                    .ok_or("The patch changed.")??;
                cx.notify();
                Ok(())
            },
        );
    }
    fn next_change(&mut self, back: bool, cx: &mut Cx) {
        self.update_diff_nav(|nav, change| nav.step(change, back));
        cx.notify();
    }
    pub(super) fn diff_controls(&self, path: &str, p: Palette, cx: &mut Cx) -> Div {
        let nav = self.view().and_then(|v| v.diff_nav.get(path));
        let active = nav.is_some_and(|n| !n.query.is_empty());
        row()
            .gap(px(3.))
            .child(tool(
                "prev-diff",
                "chevron-up",
                if active {
                    tr("Previous match")
                } else {
                    "Previous change"
                },
                cx,
                |s, _, cx| s.next_change(true, cx),
            ))
            .child(tool(
                "next-diff",
                "chevron-down",
                if active {
                    tr("Next match")
                } else {
                    "Next change"
                },
                cx,
                |s, _, cx| s.next_change(false, cx),
            ))
            .child(
                tool(
                    "find-diff",
                    "search",
                    "Find in changes",
                    cx,
                    Self::find_diff,
                )
                .when(active, |b| b.text_color(p.accent).bg(p.tinted)),
            )
    }
    pub(super) fn diff_query(&self, path: &str, p: Palette, cx: &mut Cx) -> Option<Div> {
        let nav = self
            .view()?
            .diff_nav
            .get(path)
            .filter(|nav| !nav.query.is_empty())?;
        Some(
            row()
                .w_full()
                .flex_shrink_0()
                .gap(px(8.))
                .h(px(35.))
                .px(px(14.))
                .bg(p.raised)
                .child(icon("search", 13.).text_color(p.sub))
                .child(line(nav.query.clone()).text_size(px(12.)).flex_1())
                .child(muted(p, nav.counter()))
                .child(tool(
                    "clear-diff",
                    "x",
                    tr("Clear search"),
                    cx,
                    |s, _, cx| {
                        s.update_diff_nav(|nav, _| nav.clear());
                        cx.notify();
                    },
                )),
        )
    }

    #[cfg(all(unix, feature = "ui-smoke"))]
    pub(in crate::ui) fn diff_hits(&self) -> Option<(usize, usize)> {
        let Tab::Changes(path) = self.tab() else {
            return None;
        };
        let nav = self.view()?.diff_nav.get(path)?;
        Some((nav.selected?, nav.hits.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn changes_and_literal_matches_cycle_without_selecting_the_wrong_source() {
        let change = Change::from_wire(&json!({"hunks":[
            {"oldStart":4,"newStart":8,"lines":[{"type":"header","content":"@@"},{"type":"remove","content":"[x]"},{"type":"add","content":"[X]"}]},
            {"oldStart":18,"newStart":22,"lines":[{"type":"header","content":"@@"},{"type":"add","content":"prefix [x]"}]}
        ]}));
        let mut nav = DiffNavigation::default();
        nav.step(&change, true);
        assert_eq!(nav.source_location(&change).unwrap().line, 22);
        nav.step(&change, false);
        assert_eq!(nav.source_location(&change).unwrap().line, 8);
        nav.find(&change, "[x]".into()).unwrap();
        assert_eq!(nav.hits, vec![1, 2, 4]);
        assert!(nav.source_location(&change).is_none());
        nav.step(&change, true);
        assert_eq!(nav.counter(), "3 of 3");
        nav.changed(&Change::from_wire(&json!({})));
        assert_eq!(nav.counter(), "No matches");
        assert!(nav.selected.is_none());
    }
}
