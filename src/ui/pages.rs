use super::*;
use gpui::{Div, Stateful};
mod board;
mod daemon;
mod display;
mod history;
mod monitor;
mod online;
mod orchestration;
mod providers;
mod publication;
mod schedule;
mod settings;
mod sharing;
mod skills;
mod usage;
mod workspace;

fn section(p: Palette, heading: &str) -> Div {
    col()
        .w_full()
        .flex_shrink_0()
        .gap(px(10.))
        .pt(px(16.))
        .child(
            title(heading.to_owned())
                .text_size(px(15.))
                .text_color(p.ink),
        )
}
fn card(p: Palette) -> Div {
    col()
        .w_full()
        .bg(p.bg)
        .rounded(px(10.))
        .border_1()
        .border_color(p.edge)
        .overflow_hidden()
        .flex_shrink_0()
}
fn field_row(p: Palette, name: impl Into<SharedString>, value: impl Into<SharedString>) -> Div {
    row()
        .when(language::rtl(), |s| s.flex_row_reverse())
        .gap(px(12.))
        .w_full()
        .min_h(px(40.))
        .px(px(14.))
        .flex_shrink_0()
        .child(line(name).text_color(p.sub))
        .child(spacer())
        .child(line(value).text_size(px(13.)))
}
fn blank_page(p: Palette, icon: &str, heading: &str, message: impl Into<SharedString>) -> Div {
    empty(p, icon, heading, message).min_h(px(265.))
}
pub(super) fn friendly_date(value: &Value) -> String {
    value
        .as_str()
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%b %-d, %Y · %H:%M")
                .to_string()
        })
        .unwrap_or_else(|| "—".into())
}
impl Desktop {
    fn page_body(&self, width: f32) -> Stateful<Div> {
        col()
            .id(("page", self.page as usize))
            .size_full()
            .items_center()
            .overflow_y_scroll()
            .px(px(22.))
            .pt(px(8.))
            .pb(px(32.))
            .gap(px(9.))
            .max_w(px(width))
    }
    pub(super) fn page_view(&self, window: &mut Window, cx: &mut Cx) -> AnyElement {
        let p = Palette::new(cx);
        let width = self.layout(window).center;
        if self.page == Page::Board {
            return self.board(width, p, cx);
        }
        let (heading, description) = match self.page {
            Page::History => (
                tr("History"),
                tr("Browse active and archived sessions on this host."),
            ),
            Page::Search => (
                tr("Search"),
                tr("Find agents by title, project, workspace, or branch."),
            ),
            Page::Shares => (
                tr("Sharing"),
                tr("Manage access to projects and workspaces on this host."),
            ),
            Page::Online => (
                tr("Online service"),
                tr("Connect to another computer through your Ait account."),
            ),
            Page::Schedules => (tr("Schedules"), tr("Run agent prompts on a timetable.")),
            Page::Host => (
                tr("Host monitor"),
                tr("Live resource use and Ait daemon status."),
            ),
            Page::Settings => (
                tr("Settings"),
                tr("Customize this desktop and manage the connected host."),
            ),
            Page::Usage => (tr("Usage"), tr("Account limits and provider availability.")),
            _ => return div().into_any_element(),
        };
        let mut heading_row = row()
            .when(language::rtl(), |s| s.flex_row_reverse())
            .gap(px(8.))
            .w_full()
            .pt(px(19.))
            .pb(px(9.))
            .flex_shrink_0()
            .child(
                col()
                    .gap(px(4.))
                    .flex_1()
                    .child(title(heading).text_size(px(24.)).line_height(px(32.)))
                    .child(
                        div()
                            .text_color(p.sub)
                            .text_size(px(13.))
                            .child(description),
                    ),
            );
        heading_row = match self.page {
            Page::Schedules => heading_row.child(primary(
                "add-schedule",
                tr("New schedule"),
                cx,
                Self::new_schedule,
            )),
            Page::Shares if self.supports("share.set") => {
                heading_row.child(primary("add-share", tr("New share"), cx, Self::new_share))
            }
            Page::Usage => heading_row.child(button(
                "usage-refresh",
                tr("Refresh limits"),
                cx,
                |s, _, _| s.usage_request(true),
            )),
            Page::Settings => heading_row.child(button(
                "switch-host",
                tr("Switch host…"),
                cx,
                Self::host_picker,
            )),
            _ => heading_row,
        };
        let content = match self.page {
            Page::History | Page::Search => self.history(p, cx),
            Page::Schedules => self.schedules(p, cx),
            Page::Usage => self.usage(width, p, cx),
            Page::Settings => self.settings(p, cx),
            Page::Online => self.online_view(p, cx),
            Page::Host => self.monitor(p, cx),
            Page::Shares => self.sharing(p, cx),
            _ => div(),
        };
        let error = self.overview.error.clone();
        col()
            .size_full()
            .items_center()
            .child(
                self.page_body(1030.)
                    .child(heading_row)
                    .when_some(error, |s, e| {
                        s.child(
                            row()
                                .p(px(11.))
                                .gap(px(7.))
                                .w_full()
                                .bg(p.removed)
                                .rounded(px(8.))
                                .text_color(p.danger)
                                .child(icon("circle-alert", 15.))
                                .child(div().flex_1().child(e))
                                .child(button("retry-page", tr("Retry"), cx, Self::refresh)),
                        )
                    })
                    .child(content.w_full().flex_shrink_0()),
            )
            .into_any_element()
    }

    fn overview_request(
        &mut self,
        method: &'static str,
        params: Value,
        callback: impl FnOnce(&mut Self, Value) + 'static,
    ) {
        let page = self.page;
        self.overview.loading = self.request(method, params, move |s, reply, _, _| {
            if s.page != page {
                return;
            }
            s.overview.loading = false;
            match checked(reply) {
                Ok(data) => {
                    s.overview.error = None;
                    callback(s, data);
                }
                Err(error) => s.overview.error = Some(error),
            }
        });
    }
}
