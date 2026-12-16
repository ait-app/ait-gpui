use super::*;
use gpui::Div;
mod editor;
mod explorer;
mod git;
mod links;
mod references;
mod scripts;
mod transfers;
pub(super) use editor::Document;
pub(super) use explorer::FileTree;
pub(super) use git::DiffNavigation;
#[cfg(all(feature = "ui-smoke", unix))]
pub(super) use transfers::Source as DownloadSource;
pub(super) use transfers::Transfer;

pub(super) fn file_query(cwd: &str, query: &str, include_dirs: bool, limit: u8) -> Value {
    json!({"cwd":cwd,"query":query,"includeFiles":true,"includeDirectories":include_dirs,
        "matchMode":"fuzzy","limit":limit})
}
pub(super) fn suggested_paths<'a>(
    data: &'a Value,
    cwd: &'a str,
) -> impl Iterator<Item = (String, bool)> + 'a {
    array(data, "entries").iter().filter_map(move |entry| {
        let path = entry["path"].as_str()?;
        let path = path
            .strip_prefix(cwd.trim_end_matches('/'))
            .and_then(|s| s.strip_prefix('/'))
            .unwrap_or(path);
        let folder = match entry["kind"].as_str()? {
            "directory" => true,
            "file" => false,
            _ => return None,
        };
        (!path.is_empty()
            && !path.chars().any(char::is_control)
            && !path.starts_with('/')
            && !path.split('/').any(|s| s == ".."))
        .then(|| (path.to_owned(), folder))
    })
}

pub(super) fn filename(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}
pub(super) fn parent_dir(path: &str) -> &str {
    path.rsplit_once(['/', '\\'])
        .map_or(".", |(dir, _)| if dir.is_empty() { "." } else { dir })
}
fn pretty_size(bytes: usize) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{:.1} KiB", bytes as f64 / 1024.),
        _ => format!("{:.1} MiB", bytes as f64 / 1_048_576.),
    }
}
impl Desktop {
    pub(super) fn panel_view(&self, width: f32, cx: &mut Cx) -> Div {
        let p = Palette::new(cx);
        col()
            .w(px(width))
            .min_w(px(width))
            .h_full()
            .flex_shrink_0()
            .overflow_hidden()
            .bg(p.raised)
            .child(
                row()
                    .w_full()
                    .px(px(8.))
                    .h(px(41.))
                    .flex_shrink_0()
                    .gap(px(2.))
                    .border_b_1()
                    .border_color(p.edge)
                    .children(
                        [
                            (Panel::Changes, "git-compare", tr("Changes")),
                            (Panel::Files, "files", tr("Files")),
                            (Panel::Scripts, "play", tr("Scripts")),
                        ]
                        .into_iter()
                        .enumerate()
                        .map(|(i, (panel, symbol, name))| {
                            let active = self.panel == panel;
                            clickable(("panel", i), name, cx, move |s, _, cx| {
                                s.panel = panel;
                                s.load_panel();
                                s.remember_workspace(cx);
                            })
                            .px(px(7.))
                            .h(px(27.))
                            .gap(px(5.))
                            .text_size(px(12.))
                            .aria_selected(active)
                            .when(active, |s| s.bg(p.selected).font_weight(FontWeight::MEDIUM))
                            .when(!active, |s| {
                                s.text_color(p.sub).hover(move |s| s.bg(p.hover))
                            })
                            .when(width > 328. || width < 260., |s| s.child(icon(symbol, 13.)))
                            .when(active || width >= 260., |s| s.child(line(name)))
                        }),
                    )
                    .child(spacer())
                    .child(
                        tool(
                            "refresh-panel",
                            "refresh-cw",
                            tr("Refresh panel"),
                            cx,
                            |s, _, _| s.load_panel(),
                        )
                        .size(px(24.)),
                    ),
            )
            .child(match self.panel {
                Panel::Files => self.explorer(p, cx),
                Panel::Changes => self.changes(p, cx),
                Panel::Scripts => self.scripts(p, cx),
            })
    }
}
