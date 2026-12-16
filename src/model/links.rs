//! Assistant links refer to files on the selected host. Never pass a path or
//! an unrecognized URL scheme to the system URL handler.
use markdown::mdast::Node;
use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use regex::Regex;
use std::sync::LazyLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceLocation {
    pub line: u32,
    pub column: u32,
    pub end_line: Option<u32>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct FileLink {
    pub path: String,
    pub location: Option<SourceLocation>,
    pub lookup: bool,
}

static MARKERS: LazyLock<[Regex; 4]> = LazyLock::new(|| {
    [
        r"(?i)^(.+?)#L([0-9]+)(?:C([0-9]+))?(?:-L?([0-9]+)(?:C[0-9]+)?)?$",
        r"^(.+?):([0-9]+)(?::([0-9]+))?(?:-([0-9]+)(?::[0-9]+)?)?$",
        r"^(.+?)\(([0-9]+)(?:,([0-9]+))?(?:-([0-9]+)(?:,[0-9]+)?)?\)$",
        r"(?i)^(.+?) +lines? +([0-9]+)()(?:-([0-9]+))?$",
    ]
    .map(|p| Regex::new(p).expect("source marker pattern"))
});

fn split_marker(raw: &str) -> Option<(&str, Option<SourceLocation>)> {
    for marker in MARKERS.iter() {
        if let Some(c) = marker.captures(raw) {
            let line: u32 = c[2].parse().ok()?;
            let column: u32 = match c.get(3).map(|m| m.as_str()) {
                None | Some("") => 1,
                Some(n) => n.parse().ok()?,
            };
            let end_line: Option<u32> = c.get(4).map(|n| n.as_str().parse()).transpose().ok()?;
            if line == 0 || column == 0 || end_line.is_some_and(|end| end < line) {
                return None;
            }
            let path = c.get(1)?.as_str().trim();
            return Some((
                path,
                Some(SourceLocation {
                    line,
                    column,
                    end_line,
                }),
            ));
        }
    }
    Some((raw, None))
}

fn drive(path: &str) -> bool {
    path.as_bytes().first().is_some_and(u8::is_ascii_alphabetic) && path.get(1..3) == Some(":/")
}

impl FileLink {
    pub fn parse(href: &str, root: &str) -> Option<Self> {
        if href.len() > 8192 || root.is_empty() || href.starts_with("//") {
            return None;
        }
        let decoded = percent_decode_str(href.trim()).decode_utf8().ok()?;
        if decoded.chars().any(char::is_control) {
            return None;
        }
        let (path, location) = split_marker(&decoded)?;
        let path = path.replace('\\', "/");
        let mut path = path.as_str();
        if let Some(rest) = path.strip_prefix("file:") {
            path = rest.strip_prefix("//").unwrap_or(rest);
            if !path.starts_with('/') {
                return None;
            }
            if drive(&path[1..]) {
                path = &path[1..];
            }
        }
        if path.is_empty()
            || path.starts_with("//")
            || path.starts_with('~')
            || path.ends_with('/')
            || path.contains(['#', '?'])
            || path.split('/').any(|p| p == "..")
            || path[if drive(path) { 2 } else { 0 }..].contains(':')
        {
            return None;
        }
        let lookup = !path.contains('/');
        let root = root.replace('\\', "/");
        let root = root.trim_end_matches('/');
        if path.starts_with('/') || drive(path) {
            path = path.strip_prefix(root)?.strip_prefix('/')?;
        }
        let path = path
            .split('/')
            .filter(|part| !matches!(*part, "" | "."))
            .collect::<Vec<_>>()
            .join("/");
        if path.is_empty() {
            return None;
        }
        Some(Self {
            path,
            location,
            lookup,
        })
    }
}

fn plausible_token(value: &str) -> bool {
    if value.len() > 2048
        || value.contains(['\n', '\r', '\u{60}', '<', '>', '|', '?'])
        || value.contains("://")
    {
        return false;
    }
    let Some((path, location)) = split_marker(value) else {
        return false;
    };
    if path.split(['/', '\\']).any(|p| p == "..")
        || path.starts_with('~')
        || path.contains(char::is_whitespace) && !path.contains(['/', '\\'])
    {
        return false;
    }
    let file = path.rsplit(['/', '\\']).next().unwrap_or_default();
    if file.is_empty() || file.contains(':') {
        return false;
    }
    if location.is_some()
        || matches!(
            file,
            "Makefile"
                | "Dockerfile"
                | "Containerfile"
                | "Cargo.lock"
                | "LICENSE"
                | "README"
                | "CMakeLists.txt"
                | ".gitignore"
        )
    {
        return true;
    }
    file.rsplit_once('.').is_some_and(|(_, ext)| {
        matches!(
            ext.to_ascii_lowercase().as_str(),
            "rs" | "toml"
                | "go"
                | "cpp"
                | "hpp"
                | "c"
                | "h"
                | "cc"
                | "cs"
                | "m"
                | "mm"
                | "tsx"
                | "jsx"
                | "ts"
                | "js"
                | "mjs"
                | "cjs"
                | "vue"
                | "svelte"
                | "json"
                | "md"
                | "mdx"
                | "html"
                | "css"
                | "scss"
                | "txt"
                | "yaml"
                | "yml"
                | "py"
                | "pyi"
                | "sh"
                | "fish"
                | "bash"
                | "zsh"
                | "swift"
                | "rb"
                | "php"
                | "java"
                | "kt"
                | "dart"
                | "lua"
                | "zig"
                | "ex"
                | "sql"
                | "xml"
                | "ini"
                | "cfg"
                | "proto"
                | "svg"
                | "png"
                | "jpg"
                | "jpeg"
                | "gif"
                | "webp"
                | "diff"
                | "patch"
                | "lock"
                | "log"
                | "csv"
        )
    })
}

/// Turn only standalone, file-like inline code into clickable Markdown.
/// Keep the transcript unchanged for copying, exporting, and forking.
pub(super) fn linked_code(body: &str) -> Option<String> {
    if body.len() > 1024 * 1024 || !body.contains('\u{60}') {
        return None;
    }
    let root = markdown::to_mdast(body, &markdown::ParseOptions::gfm()).ok()?;
    let mut stack = vec![&root];
    let mut output = String::new();
    let mut last = 0;
    let mut linked = 0;
    while let Some(node) = stack.pop() {
        match node {
            Node::Link(_) | Node::LinkReference(_) | Node::Code(_) => {}
            Node::InlineCode(token) if plausible_token(&token.value) => {
                let Some(pos) = &token.position else {
                    continue;
                };
                let start = pos.start.offset;
                let end = pos.end.offset;
                let literal = body.get(start..end)?;
                if !literal.starts_with('\u{60}') || !literal.ends_with('\u{60}') {
                    continue;
                }
                // Raw literals are not already escaped. Encode a literal "%"
                // too, so clicking a file named "a%20b.md" opens that file.
                let href = utf8_percent_encode(&token.value, NON_ALPHANUMERIC);
                output.push_str(body.get(last..start)?);
                output.push_str(&format!("[{literal}]({href})"));
                last = end;
                linked += 1;
                if linked >= 128 {
                    break;
                }
            }
            _ => {
                if let Some(kids) = node.children() {
                    stack.extend(kids.iter().rev());
                }
            }
        }
    }
    if last == 0 {
        return None;
    }
    output.push_str(body.get(last..)?);
    Some(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_compiler_and_markdown_coordinates() {
        for link in [
            "src/a.rs:12:2-14",
            "src/a.rs(12,2-14)",
            "file:///repo/src/a.rs#L12C2-L14",
            "/repo/./src/a.rs#L12C2-14",
        ] {
            let target = FileLink::parse(link, "/repo/").unwrap();
            assert_eq!(target.path, "src/a.rs");
            assert!(!target.lookup);
            assert_eq!(
                target.location,
                Some(SourceLocation {
                    line: 12,
                    column: 2,
                    end_line: Some(14)
                })
            );
        }
        let raw = FileLink::parse("main.rs lines 3-7", "/repo").unwrap();
        assert!(raw.lookup);
        assert_eq!(raw.location.unwrap().end_line, Some(7));
        assert_eq!(
            FileLink::parse(r"C:\repo\docs\a%20b.md:1", r"C:\repo")
                .unwrap()
                .path,
            "docs/a b.md"
        );
    }
    #[test]
    fn link_targets_stay_in_the_active_workspace() {
        for link in [
            "file://other/source.rs",
            "/repo-other/file.rs",
            "/etc/passwd",
            "../.env",
            "a/%2e%2e/b",
            "file:///repo/../outside",
            "file:relative",
            "~/other",
            "https://example.com/a.js",
            "//host/README",
            "ssh://host/file",
            "%5C%5Chost%5Cfile",
            "a%00b",
            "cmd:run",
            "javascript:alert(1)",
            "a.rs#L0",
            "a.rs:3-1",
            "src/a.rs:1:0",
            "/repo/",
            "file:///repo/",
        ] {
            assert_eq!(FileLink::parse(link, "/repo"), None, "{link}");
        }
    }
    #[test]
    fn inline_code_paths_are_escaped_once_and_existing_markup_survives() {
        let body = "文件 \u{60}src/年%20.rs:4\u{60} and [\u{60}README.md\u{60}](other.md) and \u{60}cargo test\u{60}.\n\n~~~rs\n\u{60}main.rs\u{60}\n~~~";
        let text = linked_code(body).unwrap();
        let href = text.split_once("](").unwrap().1.split(')').next().unwrap();
        let target = FileLink::parse(href, "/repo").unwrap();
        assert_eq!(target.path, "src/年%20.rs");
        assert_eq!(target.location.unwrap().line, 4);
        assert_eq!(text.matches("](").count(), 2);
        assert!(text.ends_with(body.split_once(" and ").unwrap().1));
        assert!(linked_code("plain text, \u{60}temp\u{60}, \u{60}self.value\u{60}").is_none());
    }
}
