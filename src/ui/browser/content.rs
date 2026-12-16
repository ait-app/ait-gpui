//! A static reader for an untrusted response. Tokenization collects plain
//! text and explicit link targets, never markup or an executable DOM.
use super::*;
use crate::transport::preview::Response;
use html5ever::tokenizer::{
    BufferQueue, CharacterTokens, EndTag, StartTag, TagToken, Token, TokenSink, TokenSinkResult,
    Tokenizer, states::RawKind,
};
use std::sync::Arc;

pub(super) enum Body {
    Text {
        view: String,
        source: Option<String>,
        syntax: &'static str,
    },
    Image(Arc<gpui::Image>),
}

pub(super) struct Document {
    pub status: u16,
    pub mime: String,
    pub size: usize,
    pub title: String,
    pub links: Vec<(String, String)>,
    pub body: Body,
    pub layout: Layout,
}

fn decode(content_type: &str, bytes: &[u8]) -> String {
    let charset = content_type
        .split(';')
        .skip(1)
        .filter_map(|s| s.trim().split_once('='))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("charset"))
        .and_then(|(_, v)| {
            encoding_rs::Encoding::for_label(v.trim().trim_matches(['"', '\'']).as_bytes())
        })
        .unwrap_or(encoding_rs::UTF_8);
    charset.decode(bytes).0.into_owned()
}

pub(super) fn parse(url: &Url, response: Response) -> anyhow::Result<Document> {
    let mime = response
        .content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let size = response.bytes.len();
    let mut parsed = Reader::new(url);
    if let Some(dest) = response.location {
        parsed.link("Follow redirect", &dest);
    }
    let body = if size == 0 {
        Body::Text {
            view: "Empty response body".into(),
            source: None,
            syntax: "plain",
        }
    } else if mime.starts_with("image/") && mime != "image/svg+xml" {
        Body::Image(images::decode_bytes(response.bytes).map_err(anyhow::Error::msg)?)
    } else {
        let text = decode(&response.content_type, &response.bytes);
        anyhow::ensure!(!text.contains('\0'), "Cannot display this binary response.");
        let (view, source, syntax) = match mime.as_str() {
            "text/html" | "application/xhtml+xml" => {
                let mut input = BufferQueue::default();
                input.push_back(text.as_str().into());
                let mut parser = Tokenizer::new(parsed, Default::default());
                let _ = parser.feed(&mut input);
                parser.end();
                parsed = parser.sink;
                let view = parsed.output.trim_end();
                let view = if view.is_empty() {
                    "No readable text. Choose Source to inspect the HTML. The preview does not execute JavaScript."
                } else {
                    view
                };
                (view.to_owned(), Some(text), "html")
            }
            kind if kind == "application/json" || kind.ends_with("+json") => {
                let formatted = (text.len() < 128 * 1024)
                    .then(|| serde_json::from_str::<Value>(&text).ok())
                    .flatten()
                    .and_then(|value| serde_json::to_string_pretty(&value).ok())
                    .filter(|body| body.len() <= 2 * 1024 * 1024 && body != &text);
                if let Some(view) = formatted {
                    (view, Some(text), "json")
                } else {
                    (text, None, "json")
                }
            }
            "application/javascript" | "text/javascript" => (text, None, "javascript"),
            "text/css" => (text, None, "css"),
            kind if kind.ends_with("xml") => (text, None, "xml"),
            kind if kind.starts_with("text/") || std::str::from_utf8(&response.bytes).is_ok() => {
                (text, None, "plain")
            }
            _ => anyhow::bail!("Cannot display this binary response."),
        };
        Body::Text {
            view,
            source,
            syntax,
        }
    };
    Ok(Document {
        status: response.status,
        mime: label(&mime, 80),
        size,
        title: label(&parsed.title, 100),
        links: parsed.links,
        layout: parsed.layout,
        body,
    })
}

/// Byte offsets point into the decoded plain text, never into the HTML.
#[derive(Default)]
pub(super) struct Layout {
    pub headings: BTreeMap<usize, u8>,
    pub anchors: Vec<(std::ops::Range<usize>, usize)>,
}

struct Reader {
    layout: Layout,
    base: Url,
    title: String,
    in_title: bool,
    hidden: bool,
    pre: bool,
    output: String,
    links: Vec<(String, String)>,
    anchor: Option<(String, usize)>,
    space: bool,
    candidates: usize,
}

impl Reader {
    fn new(base: &Url) -> Self {
        Self {
            layout: Layout::default(),
            base: base.clone(),
            title: String::new(),
            output: String::new(),
            in_title: false,
            hidden: false,
            pre: false,
            links: vec![],
            anchor: None,
            space: false,
            candidates: 0,
        }
    }
    fn line(&mut self) {
        if !self.output.is_empty() && !self.output.ends_with('\n') {
            self.output.push('\n')
        }
        self.space = false;
    }
    fn link(&mut self, title: &str, raw: &str) -> Option<usize> {
        if self.candidates >= 500 || raw.is_empty() || raw.len() > 4096 || raw.starts_with('#') {
            return None;
        }
        self.candidates += 1;
        let url = self.base.join(raw).ok()?;
        if url.as_str().len() > 4096 || !allowed(url.as_str()) {
            return None;
        }
        if let Some(i) = self.links.iter().position(|(_, s)| s == url.as_str()) {
            return Some(i);
        }
        let index = self.links.len();
        if index >= 100 {
            return None;
        }
        let name = label(title, 100);
        self.links.push((
            if name.is_empty() {
                label(url.as_str(), 100)
            } else {
                name
            },
            url.into(),
        ));
        Some(index)
    }
    fn anchor(&mut self) {
        if let Some((target, start)) = self.anchor.take() {
            let name = label(&self.output[start..], 100);
            if let Some(index) = self.link(&name, &target)
                && !name.is_empty()
            {
                let span = &self.output[start..];
                let first = self.output.len() - span.trim_start().len();
                self.layout
                    .anchors
                    .push((first..first + span.trim().len(), index));
            }
        }
    }
    fn text(&mut self, raw: &str) {
        if self.hidden {
            return;
        }
        if self.in_title {
            if self.title.len() < 1024 {
                self.title.extend(raw.chars().take(256))
            }
            return;
        }
        if self.pre {
            self.output.push_str(raw);
            return;
        }
        for ch in raw.chars() {
            if ch.is_whitespace() {
                self.space = true;
                continue;
            }
            if self.space && !self.output.is_empty() && !self.output.ends_with('\n') {
                self.output.push(' ')
            }
            self.space = false;
            if !ch.is_control() {
                self.output.push(ch)
            }
        }
    }
}

impl TokenSink for Reader {
    type Handle = ();
    fn process_token(&mut self, token: Token, _: u64) -> TokenSinkResult<()> {
        match token {
            CharacterTokens(data) => self.text(&data),
            TagToken(tag) => {
                let name = tag.name.as_ref();
                let start = tag.kind == StartTag;
                let attr = |key: &str| {
                    tag.attrs
                        .iter()
                        .find(|a| a.name.local.as_ref() == key)
                        .map(|a| a.value.as_ref())
                        .unwrap_or("")
                };
                match name {
                    "script" | "style" | "iframe" | "noembed" | "noframes" => {
                        self.hidden = start;
                        if start {
                            return TokenSinkResult::RawData(if name == "script" {
                                RawKind::ScriptData
                            } else {
                                RawKind::Rawtext
                            });
                        }
                    }
                    "title" => {
                        self.in_title = start;
                        if start {
                            return TokenSinkResult::RawData(RawKind::Rcdata);
                        }
                    }
                    "a" => {
                        self.anchor();
                        if start && attr("href").len() <= 4096 {
                            self.anchor = Some((attr("href").to_owned(), self.output.len()))
                        }
                    }
                    "img" if start => {
                        let alt = attr("alt");
                        if !alt.is_empty() {
                            self.text(alt)
                        }
                        self.link(if alt.is_empty() { "Image" } else { alt }, attr("src"));
                    }
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" if start => {
                        self.line();
                        if self.layout.headings.len() < 512 {
                            self.layout
                                .headings
                                .insert(self.output.len(), name.as_bytes()[1] - b'0');
                        }
                    }
                    "li" if start => {
                        self.line();
                        self.output.push_str("• ")
                    }
                    "pre" => {
                        self.line();
                        self.pre = start
                    }
                    "th" | "td" if tag.kind == EndTag => self.space = true,
                    "br" | "hr" | "li" | "p" | "section" | "main" | "article" | "div" | "tr"
                    | "header" | "footer" | "nav" | "blockquote" | "h1" | "h2" | "h3" | "h4"
                    | "h5" | "h6" => self.line(),
                    _ => (),
                }
            }
            _ => (),
        }
        TokenSinkResult::Continue
    }
    fn end(&mut self) {
        self.anchor()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(mime: &str, body: &[u8]) -> anyhow::Result<Document> {
        parse(
            &Url::parse("https://workspace.test/docs/index.html")?,
            Response {
                status: 200,
                content_type: mime.into(),
                location: None,
                bytes: body.to_vec(),
            },
        )
    }

    #[test]
    fn html_stays_inert_and_navigation_is_explicit() {
        let html = r#"<title>Test &amp; fix</title><style>body{}</style><h1>Hello   World</h1>
            <pre>x   y</pre><script>document.location='outside'</script>
            <a href='../more?q=x&amp;v=1'><b>More</b></a>
            <img alt='Picture' src='/img.png'>
            <a href='javascript:unsafe()'>Skip</a><a href='https://u:p@host.test/'>No credentials</a>
            <a href='file:///etc/hosts'>No disk</a>"#;
        let doc = page("text/html; charset=UTF-8", html.as_bytes()).unwrap();
        assert_eq!(doc.title, "Test & fix");
        assert_eq!(doc.layout.headings.get(&0), Some(&1));
        let (target, index) = doc.layout.anchors.first().unwrap();
        assert_eq!(*index, 0);
        if let Body::Text { view, .. } = &doc.body {
            assert_eq!(&view[target.clone()], "More");
        }
        assert_eq!(
            doc.links,
            vec![
                (
                    "More".to_owned(),
                    "https://workspace.test/more?q=x&v=1".into()
                ),
                (
                    "Picture".to_owned(),
                    "https://workspace.test/img.png".into()
                )
            ]
        );
        let Body::Text { view, source, .. } = doc.body else {
            panic!()
        };
        assert_eq!(source.unwrap(), html);
        assert!(view.contains("Hello World\nx   y"));
        assert!(!view.contains("body") && !view.contains("outside"));
    }

    #[test]
    fn text_decoding_and_json_inspection_preserve_raw_values() {
        let doc = page("text/plain; charset=ISO-8859-1", b"caf\xe9").unwrap();
        assert!(matches!(doc.body,Body::Text{ref view,..} if view=="café"));
        let raw = r#"{"version":1}"#;
        let doc = page("application/problem+json", raw.as_bytes()).unwrap();
        assert!(
            matches!(doc.body,Body::Text{view,source:Some(source),..} if source==raw && view.contains('\n'))
        );
        assert!(page("application/octet-stream", b"\0BAD").is_err());
        assert!(page("image/png", b"not a png").is_err());
        assert!(matches!(
            page("image/png", include_bytes!("../../../assets/icon.png"))
                .unwrap()
                .body,
            Body::Image(_)
        ));
    }

    #[test]
    fn link_budget_is_bounded_and_duplicates_are_skipped() {
        let page_links = (0..300)
            .map(|i| format!("<a href='/{i}'>a</a><a href='/{i}'>b</a>"))
            .collect::<String>();
        let doc = page("text/html", page_links.as_bytes()).unwrap();
        assert_eq!(doc.links.len(), 100);
        assert_eq!(doc.links.last().unwrap().1, "https://workspace.test/99");
    }
}
