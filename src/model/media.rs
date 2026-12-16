//! Images in user messages are raw host paths. Image destinations embedded
//! in Markdown use URL escaping. Neither form names files on the client.
use super::{array, label};
use markdown::mdast::Node;
use percent_encoding::percent_decode_str;
use serde_json::Value;
use std::{collections::HashMap, sync::Arc};

pub const PREVIEW_LIMIT: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct Picture {
    pub name: String,
    source: Arc<str>,
    escaped: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum PreviewTarget {
    Host { cwd: String, path: String },
    Web(String),
    Inline(String),
}

impl Picture {
    pub fn collect(item: &Value) -> Vec<Self> {
        let mut images = Vec::new();
        let mut add = |alt: &str, source: &str, escaped: bool| {
            if source.is_empty() || images.len() >= 50 {
                return;
            }
            let name = match alt.trim() {
                "" | "Image" => format!("Image {}", images.len() + 1),
                title => label(title, 36),
            };
            images.push(Self {
                name,
                source: Arc::from(source),
                escaped,
            });
        };
        for source in array(item, "imageSources").iter().filter_map(Value::as_str) {
            add("", source, false);
        }
        if let Some(body) = item["text"].as_str()
            && body.len() <= 1024 * 1024
            && body.contains("![")
            && let Ok(root) = markdown::to_mdast(body, &markdown::ParseOptions::gfm())
        {
            let mut definitions = HashMap::new();
            let mut references = Vec::new();
            let mut stack = vec![&root];
            while let Some(node) = stack.pop() {
                match node {
                    Node::Image(_) | Node::ImageReference(_) => references.push(node),
                    Node::Definition(d) => {
                        definitions.entry(&d.identifier).or_insert(&d.url);
                    }
                    _ => {
                        if let Some(children) = node.children() {
                            stack.extend(children.iter().rev());
                        }
                    }
                }
            }
            for node in references {
                match node {
                    Node::Image(i) => add(&i.alt, &i.url, true),
                    Node::ImageReference(r) => {
                        if let Some(url) = definitions.get(&r.identifier) {
                            add(&r.alt, url, true);
                        }
                    }
                    _ => {}
                }
            }
        }
        images
    }

    pub fn resolve(&self, root: &str, host_access: bool) -> Result<PreviewTarget, &'static str> {
        let source = self.source.trim();
        if let Some(data) = source.strip_prefix("data:") {
            let (kind, body) = data
                .split_once(";base64,")
                .ok_or("Unsupported image data.")?;
            if !matches!(
                kind,
                "image/png"
                    | "image/jpeg"
                    | "image/webp"
                    | "image/gif"
                    | "image/bmp"
                    | "image/tiff"
                    | "image/x-icon"
            ) {
                return Err("Unsupported image type.");
            }
            if body.len() > PREVIEW_LIMIT.div_ceil(3) * 4 {
                return Err("This image exceeds the 16 MiB preview limit.");
            }
            return Ok(PreviewTarget::Inline(body.to_owned()));
        }
        if source.len() > 8192 || source.chars().any(char::is_control) {
            return Err("Invalid image address.");
        }
        if let Some(url) = web_address(source) {
            return Ok(PreviewTarget::Web(url));
        }
        let mut path = source;
        let file_url = path.starts_with("file:");
        if let Some(rest) = path.strip_prefix("file:") {
            path = rest.strip_prefix("//").unwrap_or(rest);
            if !path.starts_with('/') {
                return Err("Remote file URLs are unsupported.");
            }
            if drive_absolute(&path[1..]) {
                path = &path[1..];
            }
        }
        let decoded;
        if self.escaped || file_url {
            decoded = percent_decode_str(path)
                .decode_utf8()
                .map_err(|_| "Invalid image path.")?;
            path = &decoded;
        }
        let path = path.replace('\\', "/");
        let drive = drive_absolute(&path);
        if path.is_empty()
            || path.ends_with('/')
            || path.starts_with("//")
            || path.chars().any(char::is_control)
            || path.split('/').any(|part| part == "..")
            || path[if drive { 2 } else { 0 }..].contains(':')
        {
            return Err("Invalid image path.");
        }
        let base = root.replace('\\', "/");
        let absolute = drive || path.starts_with('/') || path.starts_with("~/");
        let target = if absolute {
            let prefix = format!("{}/", base.trim_end_matches('/'));
            if !base.is_empty()
                && let Some(relative) = path.strip_prefix(&prefix)
            {
                PreviewTarget::Host {
                    cwd: root.into(),
                    path: relative.into(),
                }
            } else if host_access {
                let (parent, name) = path.rsplit_once('/').ok_or("Invalid image path.")?;
                let cwd = if parent.is_empty() || (drive && parent.len() == 2) {
                    format!("{parent}/")
                } else {
                    parent.to_owned()
                };
                PreviewTarget::Host {
                    cwd,
                    path: name.into(),
                }
            } else {
                return Err("This image is outside the shared workspace.");
            }
        } else if !root.is_empty() && !path.starts_with('~') {
            PreviewTarget::Host {
                cwd: root.into(),
                path,
            }
        } else {
            return Err("An open workspace is required to preview this image.");
        };
        Ok(target)
    }
}

fn drive_absolute(s: &str) -> bool {
    s.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && s.as_bytes().get(1) == Some(&b':')
        && matches!(s.as_bytes().get(2), Some(b'/' | b'\\'))
}

pub fn web_address(value: &str) -> Option<String> {
    if value.chars().any(char::is_control) || value.contains('\\') {
        return None;
    }
    let url = url::Url::parse(value).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none())
    .then(|| url.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn raw_sources_keep_percent_signs_and_markdown_decodes_one_level() {
        let item = json!({
            "imageSources":["/work/test%20file.png","/private/artifacts/id.png"],
            "text":"![Preview](docs/test%20file.png)\n\n`![excluded](no.png)`\n\n![Dot][a]\n\n[a]: file:///work/test%2520file.png"
        });
        let images = Picture::collect(&item);
        assert_eq!(images.len(), 4);
        let host = |cwd: &str, path: &str| PreviewTarget::Host {
            cwd: cwd.into(),
            path: path.into(),
        };
        assert_eq!(
            images[0].resolve("/work", false).unwrap(),
            host("/work", "test%20file.png")
        );
        assert_eq!(
            images[1].resolve("/work", true).unwrap(),
            host("/private/artifacts", "id.png")
        );
        assert!(images[1].resolve("/work", false).is_err());
        assert_eq!(images[2].name, "Preview");
        assert_eq!(
            images[2].resolve("/work", true).unwrap(),
            host("/work", "docs/test file.png")
        );
        assert_eq!(
            images[3].resolve("/work", false).unwrap(),
            host("/work", "test%20file.png")
        );
    }

    #[test]
    fn paths_have_host_semantics_and_web_links_require_explicit_handling() {
        let resolve = |s: &str| {
            Picture {
                name: "".into(),
                source: s.into(),
                escaped: true,
            }
            .resolve("C:\\Work", false)
        };
        for path in [
            "file://server/test",
            "//evil.test/img",
            "javascript:alert(1)",
            "%2e%2e/secrets",
            "dir/%00.png",
            "dir\\..\\file",
            "https://user:pass@localhost/",
            "file:///C:/Working/file",
            "data:text/html;base64,QQ==",
        ] {
            assert!(resolve(path).is_err(), "{path}");
        }
        assert_eq!(
            resolve("file:///C:/Work/folder/a%20b.png").unwrap(),
            PreviewTarget::Host {
                cwd: "C:\\Work".into(),
                path: "folder/a b.png".into()
            }
        );
        assert!(matches!(
            resolve("https://example.org/a.png"),
            Ok(PreviewTarget::Web(_))
        ));
        assert_eq!(
            resolve("data:image/png;base64,QQ=="),
            Ok(PreviewTarget::Inline("QQ==".into()))
        );
    }
}
