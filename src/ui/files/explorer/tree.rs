//! Cache a visible tree per workspace, including its scroll position. A
//! keystroke in the editor should not re-sort or copy a large directory.
use super::*;
use gpui::{ScrollStrategy, UniformListScrollHandle};
use std::cmp::Reverse;
use uuid::Uuid;

#[derive(Default)]
pub(in crate::ui) struct FileTree {
    pub(super) scroll: UniformListScrollHandle,
    pub(super) listing: BTreeMap<String, Vec<Value>>,
    pub(super) loading: BTreeMap<String, Uuid>,
    pub(super) error: Option<String>,
    pub(super) reveal: Option<String>,
    cached: RefCell<Option<Projection>>,
}

struct Projection {
    expanded: BTreeSet<String>,
    show_hidden: bool,
    sort: FileSort,
    rows: Rc<Vec<FileRow>>,
}

#[derive(Debug, PartialEq)]
pub(super) struct FileRow {
    pub path: String,
    pub directory: bool,
    pub depth: usize,
    pub expanded: bool,
    pub detail: String,
}

pub(super) fn hidden(path: &str) -> bool {
    path.split('/')
        .any(|part| part.starts_with('.') && !matches!(part, "." | ".."))
}

impl FileTree {
    #[cfg(all(unix, feature = "ui-smoke"))]
    pub(in crate::ui) fn loaded(&self, path: &str) -> bool {
        self.listing.contains_key(path) && !self.loading.contains_key(path)
    }
    pub(super) fn invalidate(&mut self, path: &str) {
        self.listing.retain(|key, _| !is_under(key, path));
        self.loading.retain(|key, _| !is_under(key, path));
        self.cached.get_mut().take();
    }
    pub(super) fn install(&mut self, path: String, mut entries: Vec<Value>) {
        // The server returns workspace-relative immediate children. Reject
        // unrelated paths before using an entry for a file mutation.
        entries.retain(|entry| {
            entry["path"].as_str().is_some_and(|child| {
                parent_dir(child) == path
                    && !child.starts_with(['/', '\\'])
                    && entry["name"] == filename(child)
                    && valid_filename(filename(child)).is_ok()
            })
        });
        self.listing.insert(path, entries);
        self.cached.get_mut().take();
    }
    pub(super) fn reveal_if_ready(
        &mut self,
        expanded: &BTreeSet<String>,
        hidden: bool,
        sort: FileSort,
    ) {
        let Some(target) = self.reveal.as_ref() else {
            return;
        };
        if let Some(idx) = self
            .rows(expanded, hidden, sort)
            .iter()
            .position(|item| item.path == *target)
        {
            self.scroll
                .scroll_to_item_strict(idx, ScrollStrategy::Center);
            self.reveal = None;
        }
    }
    pub(super) fn rows(
        &self,
        expanded: &BTreeSet<String>,
        show_hidden: bool,
        sort: FileSort,
    ) -> Rc<Vec<FileRow>> {
        let mut cached = self.cached.borrow_mut();
        if let Some(view) = cached.as_ref()
            && &view.expanded == expanded
            && view.show_hidden == show_hidden
            && view.sort == sort
        {
            return view.rows.clone();
        }
        let mut rows = vec![];
        let mut stack = vec![];
        let mut seen = BTreeSet::new();
        let children = |parent: &str, depth| {
            let mut entries = self
                .listing
                .get(parent)
                .into_iter()
                .flatten()
                .filter(|e| show_hidden || !e["name"].as_str().is_some_and(|s| s.starts_with('.')))
                .collect::<Vec<_>>();
            entries.sort_by_cached_key(|e| {
                let bytes = if sort == FileSort::Size {
                    e["size"].as_u64().unwrap_or_default()
                } else {
                    0
                };
                let updated = if sort == FileSort::Modified {
                    text(e, "modifiedAt")
                } else {
                    String::new()
                };
                (
                    e["kind"] != "directory",
                    Reverse(updated),
                    Reverse(bytes),
                    text(e, "name").to_lowercase(),
                )
            });
            entries.into_iter().rev().map(move |entry| (depth, entry))
        };
        stack.extend(children(".", 0));
        while let Some((depth, entry)) = stack.pop() {
            let path = entry["path"].as_str().unwrap_or_default();
            if !seen.insert(path) {
                continue;
            }
            let directory = entry["kind"] == "directory";
            let open = directory && expanded.contains(path);
            if open {
                stack.extend(children(path, depth + 1));
            }
            let detail = match sort {
                FileSort::Size if !directory => {
                    pretty_size(entry["size"].as_u64().unwrap_or_default() as usize)
                }
                FileSort::Modified => ago(&text(entry, "modifiedAt")),
                _ => String::new(),
            };
            rows.push(FileRow {
                path: path.into(),
                directory,
                depth,
                expanded: open,
                detail,
            });
        }
        let rows = Rc::new(rows);
        *cached = Some(Projection {
            expanded: expanded.clone(),
            show_hidden,
            sort,
            rows: rows.clone(),
        });
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn directory_priority_visibility_sort_order_and_cache_invalidation() {
        let mut tree = FileTree::default();
        tree.install(
            ".".into(),
            vec![
                json!({"kind":"directory","name":".cache","path":".cache"}),
                json!({"kind":"file","name":"b","path":"b","size":33,"modifiedAt":"2025"}),
                json!({"kind":"file","name":"A","path":"A","size":23,"modifiedAt":"2026"}),
                json!({"kind":"directory","name":"src","path":"src"}),
                json!({"kind":"file","name":"other","path":"../other"}),
            ],
        );
        tree.install(
            "src".into(),
            vec![json!({"kind":"file","name":"main","path":"src/main"})],
        );
        let open = BTreeSet::from(["src".into()]);
        let paths =
            |list: Rc<Vec<FileRow>>| list.iter().map(|e| e.path.clone()).collect::<Vec<_>>();
        let first = tree.rows(&open, false, FileSort::Name);
        assert!(Rc::ptr_eq(&first, &tree.rows(&open, false, FileSort::Name)));
        assert_eq!(paths(first), ["src", "src/main", "A", "b"]);
        assert_eq!(
            paths(tree.rows(&open, false, FileSort::Size)),
            ["src", "src/main", "b", "A"]
        );
        assert_eq!(
            paths(tree.rows(&open, true, FileSort::Modified)),
            [".cache", "src", "src/main", "A", "b"]
        );
        tree.invalidate("src");
        assert_eq!(
            paths(tree.rows(&open, false, FileSort::Name)),
            ["src", "A", "b"]
        );
        assert!(hidden("src/.profile/test"));
        assert!(!hidden("./folder/a.rs"));
    }
}
