//! Fetch icons by project revision. Host-supplied bytes are normalized to
//! small, static PNGs off the UI thread. SVG may not load external resources.
use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use resvg::{tiny_skia, usvg};
use std::{
    io::{Cursor, Read},
    path::Path,
    sync::Arc,
};
use uuid::Uuid;

const MAX_ICON: usize = 512 * 1024;
const THUMB: u32 = 48;

fn raster(bytes: &[u8], max: u32) -> Option<image::DynamicImage> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    if !matches!(
        reader.format()?,
        image::ImageFormat::Png
            | image::ImageFormat::Jpeg
            | image::ImageFormat::WebP
            | image::ImageFormat::Gif
            | image::ImageFormat::Ico
    ) {
        return None;
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(max);
    limits.max_image_height = Some(max);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let picture = reader.decode().ok()?;
    (picture.width() == picture.height() && picture.width() > 0).then_some(picture)
}

fn thumbnail(icon: &Value) -> Option<Vec<u8>> {
    let encoded = icon["data"].as_str()?;
    if encoded.len() > MAX_ICON.div_ceil(3) * 4 {
        return None;
    }
    let bytes = STANDARD.decode(encoded).ok()?;
    if bytes.len() > MAX_ICON {
        return None;
    }
    if icon["mimeType"] == "image/svg+xml" {
        if bytes.len() > 32 * 1024 {
            return None;
        }
        let options = usvg::Options {
            image_href_resolver: usvg::ImageHrefResolver {
                resolve_data: Box::new(|_, _, _| None),
                resolve_string: Box::new(|_, _| None),
            },
            ..Default::default()
        };
        let tree = usvg::Tree::from_str(std::str::from_utf8(&bytes).ok()?, &options).ok()?;
        let mut map = tiny_skia::Pixmap::new(THUMB, THUMB)?;
        let size = tree.size();
        let scale = THUMB as f32 / size.width().max(size.height());
        let transform = tiny_skia::Transform::from_row(
            scale,
            0.,
            0.,
            scale,
            (THUMB as f32 - size.width() * scale) / 2.,
            (THUMB as f32 - size.height() * scale) / 2.,
        );
        resvg::render(&tree, transform, &mut map.as_mut());
        return map.encode_png().ok();
    }
    let image = raster(&bytes, 4096)?.thumbnail(THUMB, THUMB);
    let mut target = Cursor::new(Vec::new());
    image.write_to(&mut target, image::ImageFormat::Png).ok()?;
    Some(target.into_inner())
}

fn read_custom(path: &Path) -> Result<Value, String> {
    if !path.is_file() {
        return Err("Choose a regular image file.".into());
    }
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut bytes = vec![];
    file.take(MAX_ICON as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > MAX_ICON || raster(&bytes, 1024).is_none() {
        return Err(
            "Choose a square PNG, JPG, GIF, ICO or WebP up to 1024 pixels and 512 KiB.".into(),
        );
    }
    Ok(json!({"type":"upload","data":STANDARD.encode(&bytes)}))
}

struct ProjectIcon {
    revision: Option<String>,
    request: Uuid,
    image: Option<Arc<gpui::Image>>,
}

#[derive(Default)]
pub(super) struct IconCache {
    entries: BTreeMap<String, ProjectIcon>,
    queue: std::collections::VecDeque<String>,
    pending: BTreeSet<Uuid>,
}

impl IconCache {
    pub fn get(&self, id: &str) -> Option<Arc<gpui::Image>> {
        self.entries.get(id)?.image.clone()
    }
}

impl Desktop {
    pub(super) fn sync_project_icons(&mut self) {
        if !self.connection.ready || !self.supports("project.icon.get") {
            return;
        }
        let icons = &mut self.project_icons;
        let projects = &self.dir.projects.rows;
        icons.entries.retain(|id, cached| {
            projects
                .get(id)
                .is_some_and(|project| project.project_custom_icon_revision == cached.revision)
        });
        icons.queue = projects
            .keys()
            .filter(|id| !icons.entries.contains_key(*id))
            .cloned()
            .collect();
        self.fetch_project_icons();
    }

    fn fetch_project_icons(&mut self) {
        while self.project_icons.pending.len() < 3 {
            let Some(id) = self.project_icons.queue.pop_front() else {
                break;
            };
            let Some(project) = self.dir.projects.rows.get(&id) else {
                continue;
            };
            let revision = project.project_custom_icon_revision.clone();
            let request = Uuid::new_v4();
            let target = id.clone();
            let sent = self.request(
                "project.icon.get",
                json!({"projectId":id}),
                move |s, result, _, cx| {
                    let response = result.ok().filter(|data| data["projectId"] == target);
                    if let Some(data) = response
                        && data["icon"].is_object()
                    {
                        cx.spawn(async move |view, cx| {
                            let png = cx
                                .background_executor()
                                .spawn(async move { thumbnail(&data["icon"]) })
                                .await;
                            let _ =
                                view.update(cx, |s, cx| s.finish_icon(&target, request, png, cx));
                        })
                        .detach();
                    } else {
                        s.finish_icon(&target, request, None, cx);
                    }
                },
            );
            if !sent {
                break;
            }
            self.project_icons.pending.insert(request);
            self.project_icons.entries.insert(
                id,
                ProjectIcon {
                    revision,
                    request,
                    image: None,
                },
            );
        }
    }

    fn finish_icon(&mut self, id: &str, request: Uuid, png: Option<Vec<u8>>, cx: &mut Cx) {
        if !self.project_icons.pending.remove(&request) {
            return;
        }
        if let Some(cached) = self.project_icons.entries.get_mut(id)
            && cached.request == request
        {
            cached.image =
                png.map(|bytes| Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, bytes)));
            cx.notify();
        }
        self.fetch_project_icons();
    }

    pub(super) fn set_project_icon(&mut self, id: String, source: Value) {
        self.rpc(
            "project.icon.set",
            json!({"projectId":id,"source":source}),
            move |s, _, _, _| {
                s.project_icons.entries.remove(&id);
                s.sync_project_icons();
                s.success("Project icon updated");
            },
        );
    }

    pub(super) fn pick_project_icon(&mut self, id: String, window: &mut Window, cx: &mut Cx) {
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Use project icon".into()),
        });
        let host = self.host_id().to_owned();
        cx.spawn_in(window, async move |view, cx| {
            let result = match paths.await {
                Ok(Ok(Some(mut paths))) => {
                    let Some(path) = paths.pop() else { return };
                    cx.background_executor()
                        .spawn(async move { read_custom(&path) })
                        .await
                }
                Ok(Err(error)) => Err(error.to_string()),
                _ => return,
            };
            let _ = view.update_in(cx, |s, _, cx| {
                if s.host_id() != host || !s.dir.projects.rows.contains_key(&id) {
                    return;
                }
                match result {
                    Ok(source) => s.set_project_icon(id, source),
                    Err(error) => s.fail(error),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn thumbnails_reject_invalid_input_and_bound_raster_and_vector_sizes() {
        let upload = read_custom(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("assets/icon.png")
                .as_path(),
        )
        .unwrap();
        let icon = json!({"mimeType":"image/png","data":upload["data"]});
        let vector = r#"<svg width="1024" height="1024" xmlns="http://www.w3.org/2000/svg"><circle cx="500" cy="500" r="300" fill="orange"/></svg>"#;
        let svg = json!({"mimeType":"image/svg+xml","data":STANDARD.encode(vector)});
        for entry in [icon, svg] {
            let bytes = thumbnail(&entry).unwrap();
            assert_eq!(raster(&bytes, THUMB).unwrap().width(), THUMB);
        }
        assert!(thumbnail(&json!({"mimeType":"image/png","data":"AA=="})).is_none());
        assert!(thumbnail(&json!({"data":"?!"})).is_none());
    }
}
