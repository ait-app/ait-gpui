use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use std::{io::Read, path::PathBuf};

fn image_attachment(name: String, mime: &str, data: &[u8]) -> Result<Attachment, String> {
    if data.len() > PREVIEW_LIMIT {
        return Err(format!("{name} exceeds the 16 MiB attachment limit."));
    }
    Ok(Attachment {
        name,
        image: true,
        file: None,
        payload: json!({"data":STANDARD.encode(data),"mimeType":mime}),
    })
}
fn file_attachment(path: PathBuf) -> Result<Attachment, String> {
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    if !path.is_file() {
        return Err("Choose a regular file.".into());
    }
    let file = std::fs::File::open(&path).map_err(|e| format!("{name} · {e}"))?;
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.len() > LocalFile::MAX_SIZE as u64 {
        return Err("Choose a regular file no larger than 256 MiB.".into());
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(LocalFile::MAX_SIZE as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    let mime = match path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => "image/png",
        "jpeg" | "jpg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        "mp3" => "audio/mpeg",
        "ogg" => "audio/ogg",
        "mp4" => "video/mp4",
        _ => "application/octet-stream",
    };
    if mime.starts_with("image/") && bytes.len() <= PREVIEW_LIMIT {
        return image_attachment(name, mime, &bytes);
    }
    if mime == "application/octet-stream"
        && bytes.len() <= 128 * 1024
        && let Ok(body) = std::str::from_utf8(&bytes)
        && !body.contains('\0')
    {
        let payload = json!({"type":"text","mimeType":"text/plain","title":name,"text":body});
        if serde_json::to_vec(&payload).is_ok_and(|p| p.len() <= 128 * 1024) {
            return Ok(Attachment {
                name,
                image: false,
                payload,
                file: None,
            });
        }
    }
    LocalFile::new(name, mime, bytes).map(LocalFile::attachment)
}

impl Desktop {
    pub(super) fn add_attachment(&mut self, attachment: Attachment) {
        if let Some(file) = &attachment.file {
            if !self.supports("file.upload") {
                self.fail("This host or share only accepts inline text and images.");
                return;
            }
            let bytes: usize = self
                .drafts
                .values()
                .flat_map(|d| d.attachments.iter())
                .filter_map(|item| item.file.as_ref().map(|file| file.bytes.len()))
                .sum();
            if bytes + file.bytes.len() > LocalFile::MAX_SIZE {
                self.fail(
                    "Send or remove existing file attachments to stay under 256 MiB per window.",
                );
                return;
            }
        }
        let draft = self.drafts.entry(self.draft_key.clone()).or_default();
        draft.attachments.push(attachment);
        draft.changed();
    }
    pub(super) fn attach_files(&mut self, window: &mut Window, cx: &mut Cx) {
        let picker = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(tr("Attach").into()),
        });
        let host = self.host_id().to_owned();
        let key = self.draft_key.clone();
        cx.spawn_in(window, async move |view, cx| {
            let paths = picker.await;
            let _ = view.update_in(cx, |s, w, cx| {
                if s.host_id() != host || s.draft_key != key {
                    return;
                }
                match paths {
                    Ok(Ok(Some(paths))) => s.read_attachments(paths, w, cx),
                    Ok(Err(e)) => s.fail(e.to_string()),
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(in crate::ui) fn read_attachments(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Cx,
    ) {
        let host = self.host_id().to_owned();
        let key = self.draft_key.clone();
        cx.spawn_in(window, async move |view, cx| {
            for path in paths {
                let result = cx
                    .background_executor()
                    .spawn(async move { file_attachment(path) })
                    .await;
                let valid = view.update_in(cx, |s, _, cx| {
                    if s.host_id() != host || s.draft_key != key {
                        return false;
                    }
                    match result {
                        Ok(a) => s.add_attachment(a),
                        Err(e) => s.fail(e),
                    }
                    cx.notify();
                    true
                });
                if !matches!(valid, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }
    pub(super) fn drop_files(&mut self, paths: &gpui::ExternalPaths, w: &mut Window, cx: &mut Cx) {
        self.read_attachments(paths.paths().to_vec(), w, cx);
    }
    pub(super) fn composer_input(&self, cx: &mut Cx) -> Textarea {
        let view = cx.weak_entity();
        Textarea::new(&self.composer)
            .appearance(false)
            .bordered(false)
            .on_paste(move |item, window, cx| {
                for entry in item.entries() {
                    match entry {
                        gpui::ClipboardEntry::Image(image) => {
                            let attached = image_attachment(
                                "Clipboard image".into(),
                                image.format().mime_type(),
                                image.bytes(),
                            );
                            return view
                                .update(cx, |s, cx| {
                                    match attached {
                                        Ok(a) => s.add_attachment(a),
                                        Err(e) => s.fail(e),
                                    }
                                    cx.notify();
                                })
                                .is_ok();
                        }
                        gpui::ClipboardEntry::ExternalPaths(paths) => {
                            return view
                                .update(cx, |s, cx| s.drop_files(paths, window, cx))
                                .is_ok();
                        }
                        _ => {}
                    }
                }
                false
            })
    }
    fn preview_attachment(&mut self, index: usize, w: &mut Window, cx: &mut Cx) {
        let Some(item) = self
            .drafts
            .get(&self.draft_key)
            .and_then(|d| d.attachments.get(index))
        else {
            return;
        };
        if item.image {
            self.preview_image(item.name.clone(), text(&item.payload, "data"), w, cx);
            return;
        }
        let preview = if let Some(local) = &item.file {
            format!(
                "{} bytes · {}\n\nAit will save a copy on the connected host when you send. The agent will receive the host file path.",
                local.bytes.len(),
                local.mime
            )
        } else if item.payload["type"] == "review" {
            array(&item.payload, "comments")
                .iter()
                .map(|c| {
                    format!(
                        "**{}** · {} line {}\n\n{}\n\n~~~~\n{}\n~~~~",
                        text(c, "filePath"),
                        text(c, "side"),
                        c["lineNumber"],
                        text(c, "body"),
                        text(&c["context"]["targetLine"], "content")
                    )
                })
                .collect::<Vec<_>>()
                .join("\n\n---\n\n")
        } else if item.payload["type"] == "uploaded_file" {
            format!(
                "Uploaded to the host\n\n~~~~\n{}\n~~~~",
                text(&item.payload, "path")
            )
        } else {
            text(&item.payload, "text")
        };
        self.reader(item.name.clone(), preview, Vec::new(), w, cx);
    }

    pub(super) fn attachment_strip(&self, p: Palette, cx: &mut Cx) -> Option<AnyElement> {
        let draft = self.drafts.get(&self.draft_key)?;
        let list = &draft.attachments;
        if list.is_empty() {
            return None;
        }
        Some(
            row()
                .id("attachments")
                .flex_shrink_0()
                .gap(px(6.))
                .w_full()
                .overflow_x_scroll()
                .px(px(6.))
                .pb(px(6.))
                .children(list.iter().enumerate().map(|(i, item)| {
                    let kind = if item.image {
                        "image"
                    } else if item.file.is_some() {
                        "upload"
                    } else if item.payload["type"] == "review" {
                        "message-square"
                    } else {
                        "file-text"
                    };
                    let name = label(&item.name, 28);
                    let name = match &item.file {
                        Some(file) if draft.sending => {
                            let done = file.acknowledged.load(std::sync::atomic::Ordering::Relaxed);
                            format!("{name} · {}%", 100 * done / file.bytes.len().max(1))
                        }
                        Some(_) => format!("{name} · Upload on send"),
                        None => name,
                    };
                    row()
                        .gap(px(5.))
                        .rounded(px(6.))
                        .h(px(28.))
                        .pl(px(7.))
                        .bg(p.hover)
                        .flex_shrink_0()
                        .child(
                            clickable(("attachment", i), name.clone(), cx, move |s, w, cx| {
                                s.preview_attachment(i, w, cx)
                            })
                            .h_full()
                            .gap(px(5.))
                            .child(icon(kind, 13.).text_color(p.sub))
                            .child(line(name).text_size(px(12.)))
                            .hover(move |row| row.text_color(p.accent)),
                        )
                        .child(
                            tool(
                                ("detach", i),
                                "x",
                                "Remove attachment",
                                cx,
                                move |s, _, _| {
                                    if let Some(draft) = s.drafts.get_mut(&s.draft_key)
                                        && i < draft.attachments.len()
                                    {
                                        draft.attachments.remove(i);
                                        draft.changed();
                                    }
                                },
                            )
                            .size(px(22.)),
                        )
                }))
                .into_any_element(),
        )
    }
}
