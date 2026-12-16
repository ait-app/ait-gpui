use super::*;
use gpui::{PathBuilder, canvas, fill, relative};

fn number(v: &Value) -> f32 {
    v.as_f64().unwrap_or(0.) as f32
}
fn bytes(amount: f32) -> String {
    let mut value = amount;
    for unit in ["B", "KiB", "MiB", "GiB", "TiB"] {
        if value < 1024. || unit == "TiB" {
            return format!("{value:.1} {unit}");
        }
        value /= 1024.;
    }
    String::new()
}
pub(super) fn bar(p: Palette, pct: f32, color: Hsla) -> Div {
    div()
        .w_full()
        .h(px(6.))
        .flex_shrink_0()
        .bg(p.hover)
        .rounded_full()
        .overflow_hidden()
        .child(
            div()
                .w(relative(pct.clamp(0., 1.)))
                .rounded_full()
                .h_full()
                .bg(color),
        )
}
fn chart(p: Palette, points: Vec<f32>, color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, w, _| {
            let h = f32::from(bounds.size.height);
            let width = f32::from(bounds.size.width);
            for index in 0..=3 {
                let pos = bounds.origin + point(px(0.), px(h * index as f32 / 3.));
                w.paint_quad(fill(
                    Bounds::new(pos, size(bounds.size.width, px(1.))),
                    p.edge.opacity(0.65),
                ));
            }
            let mut graph = PathBuilder::stroke(px(1.7));
            for (idx, value) in points.iter().enumerate() {
                let x = width * (1. - ((points.len() - 1 - idx) as f32 / 89.));
                let pt =
                    bounds.origin + point(px(x), px((h - 3.) * (1. - value.clamp(0., 1.)) + 1.5));
                if idx == 0 {
                    graph.move_to(pt);
                } else {
                    graph.line_to(pt);
                }
            }
            if points.len() > 1
                && let Ok(path) = graph.build()
            {
                w.paint_path(path, color);
            }
        },
    )
    .w_full()
    .h(px(68.))
}

fn metric(p: Palette, label: &str, value: String, points: Vec<f32>, color: Hsla) -> Div {
    card(p)
        .flex_1()
        .min_w_0()
        .p(px(15.))
        .gap(px(10.))
        .child(muted(p, label.to_owned()))
        .child(title(value).text_size(px(20.)).line_height(px(27.)))
        .child(chart(p, points, color))
}

impl Desktop {
    pub(in crate::ui) fn sample_host(&mut self) {
        if self.overview.stats_pending {
            return;
        }
        self.overview.stats_pending = self.request(
            "daemon.host_stats",
            json!({"includeHistory":true}),
            |s, reply, _, _| {
                s.overview.stats_pending = false;
                if s.page != Page::Host {
                    return;
                }
                match checked(reply) {
                    Ok(data) => {
                        s.overview.warming_samples = 0;
                        s.overview.stats = data;
                        s.overview.error = None;
                    }
                    // The first request starts the lazy sampler. Ait returns
                    // daemon_io until the first asynchronous sample is ready.
                    Err(e)
                        if e.ends_with("(daemon_io)")
                            && s.overview.stats.is_null()
                            && s.overview.warming_samples < 3 =>
                    {
                        s.overview.warming_samples += 1;
                    }
                    Err(e) => s.overview.error = Some(e),
                }
            },
        );
    }
    pub(super) fn monitor(&self, p: Palette, _: &mut Cx) -> Div {
        let stats = &self.overview.stats;
        let status = &self.overview.status;
        let mut content = col().gap(px(12.));
        if stats.is_object() {
            let current = &stats["current"];
            let history = array(stats, "history");
            let samples = |key: &str, max: f32| {
                history
                    .iter()
                    .map(|e| number(&e[key]) / max.max(1.))
                    .collect()
            };
            let peak = |key: &str| {
                history
                    .iter()
                    .fold(1f32, |value, e| value.max(number(&e[key])))
            };
            let total = number(&current["memoryTotalBytes"]);
            let used = number(&current["memoryUsedBytes"]);
            let memory = if total > 0. {
                format!("{:.0}% · {}", used * 100. / total, bytes(used))
            } else {
                "—".into()
            };
            let cpu = current["cpuPercent"]
                .as_f64()
                .map(|n| format!("{n:.1}%"))
                .unwrap_or_else(|| "—".into());
            let rate = |key: &str| {
                current[key]
                    .as_f64()
                    .map(|n| format!("{}/s", bytes(n as f32)))
                    .unwrap_or_else(|| "—".into())
            };
            content = content
                .child(
                    row()
                        .w_full()
                        .gap(px(12.))
                        .child(metric(
                            p,
                            &format!("CPU · {} cores", stats["cpuCount"]),
                            cpu,
                            samples("cpuPercent", 100.),
                            p.blue,
                        ))
                        .child(metric(
                            p,
                            tr("Memory"),
                            memory,
                            samples("memoryUsedBytes", total),
                            p.accent,
                        )),
                )
                .child(
                    row()
                        .w_full()
                        .gap(px(12.))
                        .child(metric(
                            p,
                            "Network in",
                            rate("rxBytesPerSecond"),
                            samples("rxBytesPerSecond", peak("rxBytesPerSecond")),
                            p.blue,
                        ))
                        .child(metric(
                            p,
                            "Network out",
                            rate("txBytesPerSecond"),
                            samples("txBytesPerSecond", peak("txBytesPerSecond")),
                            p.orange,
                        )),
                );
            let disks = array(stats, "disks");
            if !disks.is_empty() {
                content = content.child(section(p, "Storage").child(card(p).children(
                    disks.iter().map(|disk| {
                        let total = number(&disk["totalBytes"]);
                        let free = number(&disk["availableBytes"]);
                        let fraction = 1. - free / total.max(1.);
                        col()
                            .w_full()
                            .px(px(15.))
                            .py(px(13.))
                            .gap(px(8.))
                            .child(
                                row()
                                    .gap(px(7.))
                                    .child(icon("hard-drive", 14.))
                                    .child(line(text(disk, "mount")).flex_1())
                                    .child(muted(
                                        p,
                                        format!("{} free of {}", bytes(free), bytes(total)),
                                    )),
                            )
                            .child(bar(
                                p,
                                fraction,
                                if fraction > 0.9 { p.orange } else { p.blue },
                            ))
                    }),
                )));
            }
        } else if self.overview.error.is_none() {
            content = content.child(blank_page(
                p,
                "activity",
                tr("Collecting samples…"),
                "Waiting for the host’s first reading.",
            ));
        }
        let uptime = stats["uptimeSeconds"]
            .as_u64()
            .map(|s| format!("{}d {}h {}m", s / 86400, s / 3600 % 24, s / 60 % 60))
            .unwrap_or_else(|| "—".into());
        content.child(
            section(p, "Ait daemon").child(
                card(p)
                    .child(field_row(p, "Server", self.connection.host()))
                    .child(field_row(p, "Version", text(status, "version")))
                    .child(field_row(p, "Host OS", text(stats, "platform")))
                    .child(field_row(p, "Host uptime", uptime))
                    .child(field_row(
                        p,
                        "Daemon started",
                        friendly_date(&status["startedAt"]),
                    ))
                    .child(field_row(
                        p,
                        "Latency",
                        self.connection
                            .latency
                            .map(|ms| format!("{ms} ms"))
                            .unwrap_or_else(|| "—".into()),
                    ))
                    .child(field_row(p, "Server ID", self.host_id().to_string())),
            ),
        )
    }
}
