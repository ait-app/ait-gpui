//! Host images and pasted files are untrusted. Never hand their original
//! payloads or network URLs to the renderer.
use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};
use std::{io::Cursor, sync::Arc};
use uuid::Uuid;

const MAX_WIDTH: u32 = 8192;
const MAX_BYTES: u64 = 128 * 1024 * 1024;
const DISPLAY_BOUND: u32 = 2048;

pub(super) fn decode(encoded: &str) -> Result<Arc<gpui::Image>, String> {
    const SIZE_ERROR: &str = "This image exceeds the 16 MiB preview limit.";
    const RASTER_ERROR: &str = "The image is damaged or too large to preview.";
    if encoded.len() > PREVIEW_LIMIT.div_ceil(3) * 4 {
        return Err(SIZE_ERROR.into());
    }
    let input = STANDARD.decode(encoded).map_err(|_| RASTER_ERROR)?;
    if input.len() > PREVIEW_LIMIT {
        return Err(SIZE_ERROR.into());
    }
    decode_bytes(input)
}

pub(super) fn decode_bytes(input: Vec<u8>) -> Result<Arc<gpui::Image>, String> {
    const RASTER_ERROR: &str = "The image is damaged or too large to preview.";
    let mut reader = ImageReader::new(Cursor::new(input))
        .with_guessed_format()
        .map_err(|_| RASTER_ERROR)?;
    if !matches!(
        reader.format(),
        Some(
            ImageFormat::Jpeg
                | ImageFormat::Gif
                | ImageFormat::Png
                | ImageFormat::WebP
                | ImageFormat::Ico
                | ImageFormat::Bmp
                | ImageFormat::Tiff
        )
    ) {
        return Err("This file does not contain a supported image.".into());
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_WIDTH);
    limits.max_image_height = Some(MAX_WIDTH);
    limits.max_alloc = Some(MAX_BYTES);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|_| RASTER_ERROR)?;
    let (width, height) = decoder.dimensions();
    if width == 0
        || height == 0
        || width > MAX_WIDTH
        || height > MAX_WIDTH
        || decoder.total_bytes() > MAX_BYTES
    {
        return Err(RASTER_ERROR.into());
    }
    let orientation = decoder.orientation().ok();
    let mut picture = DynamicImage::from_decoder(decoder).map_err(|_| RASTER_ERROR)?;
    if width > DISPLAY_BOUND || height > DISPLAY_BOUND {
        picture = picture.thumbnail(DISPLAY_BOUND, DISPLAY_BOUND);
    }
    if let Some(orientation) = orientation {
        picture.apply_orientation(orientation);
    }
    let mut target = Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(picture.into_rgba8())
        .write_to(&mut target, ImageFormat::Png)
        .map_err(|_| RASTER_ERROR)?;
    Ok(Arc::new(gpui::Image::from_bytes(
        gpui::ImageFormat::Png,
        target.into_inner(),
    )))
}

impl Desktop {
    fn decode_in_dialog(&self, id: Uuid, data: String, w: &mut Window, cx: &mut Cx) {
        cx.spawn_in(w, async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { decode(&data) })
                .await;
            let _ = view.update_in(cx, |s, w, cx| s.finish_image(id, result, w, cx));
        })
        .detach();
    }

    pub(super) fn preview_image(
        &mut self,
        title: String,
        data: String,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let id = self.progress(title, "Preparing preview…", w, cx);
        self.decode_in_dialog(id, data, w, cx);
    }

    pub(super) fn preview_picture(&mut self, picture: &Picture, w: &mut Window, cx: &mut Cx) {
        match picture.resolve(self.cwd(), self.scope().host_access()) {
            Ok(PreviewTarget::Host { cwd, path }) => {
                let id = self.progress(picture.name.clone(), "Loading image from the host…", w, cx);
                let params = json!({"cwd":cwd,"path":path,"mode":"file","acceptBinary":true,
                    "maxBytes":PREVIEW_LIMIT});
                if !self.request("fs.explorer", params, move |s, reply, w, cx| {
                    if !s.in_progress(id) {
                        return;
                    }
                    match checked(reply) {
                        Ok(mut data) if data["file"]["kind"] == "binary" => {
                            if let Value::String(bytes) = data["file"]["content"].take() {
                                s.decode_in_dialog(id, bytes, w, cx);
                            } else {
                                s.finish_image(
                                    id,
                                    Err("The host returned no image data.".into()),
                                    w,
                                    cx,
                                );
                            }
                        }
                        Ok(_) => s.finish_image(
                            id,
                            Err("The host did not return a binary image.".into()),
                            w,
                            cx,
                        ),
                        Err(e) => s.finish_image(id, Err(e), w, cx),
                    }
                }) {
                    self.dismiss(w, cx);
                }
            }
            Ok(PreviewTarget::Inline(data)) => {
                self.preview_image(picture.name.clone(), data, w, cx)
            }
            Ok(PreviewTarget::Web(url)) => {
                self.form(
                    "Open external image?",
                    label(&url, 500),
                    tr("Open in browser"),
                    Vec::new(),
                    w,
                    cx,
                    move |_, _, _, cx| {
                        cx.open_url(&url);
                        Ok(())
                    },
                );
            }
            Err(e) => self.fail(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previews_are_static_and_bounded_and_do_not_trust_extensions() {
        assert!(decode("invalid").is_err());
        assert!(decode(&STANDARD.encode(b"<svg/>")).is_err());
        let png = include_bytes!("../../assets/icon.png");
        let decoded = decode(&STANDARD.encode(png)).unwrap();
        assert_eq!(decoded.format(), gpui::ImageFormat::Png);
        for width in [3072, MAX_WIDTH + 1] {
            let mut data = Cursor::new(Vec::new());
            DynamicImage::new_rgb8(width, 12)
                .write_to(&mut data, ImageFormat::Png)
                .unwrap();
            let result = decode(&STANDARD.encode(data.into_inner()));
            if width > MAX_WIDTH {
                assert!(result.is_err());
            } else {
                let preview = result.unwrap();
                assert_eq!(
                    image::load_from_memory(preview.bytes()).unwrap().width(),
                    DISPLAY_BOUND
                );
            }
        }
    }
}
