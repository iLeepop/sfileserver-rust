use crate::io::Entry;

/// Which listing interface to render for a directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ui {
    /// Plain list of links: one `<a>` and a `<br>` per entry, no CSS or JS.
    Simple,
    /// Two-pane workspace: directory entries on the left, preview on the right.
    Styled,
}

/// Render the HTML body for a directory listing.
///
/// Entries are sorted directories first, then by name, so both interfaces show
/// the same order.
pub fn content(dir_path: &str, mut entries: Vec<Entry>, ui: Ui) -> String {
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.cmp(&b.name)));
    match ui {
        Ui::Simple => simple(dir_path, &entries),
        Ui::Styled => workspace(dir_path, &entries),
    }
}

// ---------------------------------------------------------------------------
// Simple interface (kept byte-for-byte compatible with the original output)
// ---------------------------------------------------------------------------

fn simple(dir_path: &str, entries: &[Entry]) -> String {
    let mut content = String::new();
    if let Some(parent) = parent_of(dir_path) {
        content += &format!("<a href=\"{}\">../</a><br>", encode_href(parent));
    }
    for entry in entries {
        let path = join_url(dir_path, &entry.name);
        if entry.is_dir {
            content += &format!(
                "<a href=\"{}\">/{}/</a><br>",
                encode_href(&path),
                escape_html(&entry.name)
            );
        } else {
            content += &format!(
                "<a href=\"{}\">{}</a><br>",
                encode_href(&path),
                escape_html(&entry.name)
            );
        }
    }
    content
}

// ---------------------------------------------------------------------------
// Styled interface: entries on the left, preview on the right
// ---------------------------------------------------------------------------

fn workspace(dir_path: &str, entries: &[Entry]) -> String {
    let title = escape_html(&page_title(dir_path));

    let mut list = String::with_capacity(entries.len() * 320);
    if let Some(parent) = parent_of(dir_path) {
        let href = encode_href(parent);
        list.push_str(&format!(
            "<li class=\"entry\"><a class=\"entry-link\" href=\"{href}\" title=\"上级目录\"><svg class=\"icon ico--up\" aria-hidden=\"true\"><use href=\"#i-up\"></use></svg><span class=\"label\">../</span></a></li>\n"
        ));
    }
    for entry in entries {
        list.push_str(&entry_row(dir_path, entry));
    }
    if entries.is_empty() {
        list.push_str("<li class=\"list-empty\">空目录</li>\n");
    }

    let mut html = String::with_capacity(12 * 1024 + list.len());
    html.push_str(
        "<!DOCTYPE html>\n<html lang=\"zh-CN\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<meta name=\"color-scheme\" content=\"light dark\">\n<meta name=\"robots\" content=\"noindex\">\n",
    );
    html.push_str(&format!("<title>{title} · sfileserver</title>\n"));
    html.push_str(FAVICON);
    html.push_str("<style>\n");
    html.push_str(WORKSPACE_CSS);
    html.push_str("</style>\n</head>\n<body>\n");
    html.push_str(SPRITE);
    html.push_str(
        "<aside class=\"sidebar\" aria-label=\"目录\">\n<div class=\"side-head\">\n<div class=\"brand\"><svg class=\"icon brand-icon\" aria-hidden=\"true\"><use href=\"#i-folder\"></use></svg><span>sfileserver</span></div>\n",
    );
    html.push_str(&format!(
        "<nav class=\"crumbs\" aria-label=\"当前路径\">{}</nav>\n</div>\n",
        crumbs(dir_path)
    ));
    html.push_str("<ul class=\"list\" role=\"list\">\n");
    html.push_str(&list);
    html.push_str("</ul>\n</aside>\n");
    html.push_str(PANE);
    html.push_str("<script>\n");
    html.push_str(WORKSPACE_JS);
    html.push_str("</script>\n</body>\n</html>\n");
    html
}

fn entry_row(dir_path: &str, entry: &Entry) -> String {
    let href = encode_href(&join_url(dir_path, &entry.name));
    let name = escape_html(&entry.name);
    let kind = Kind::of(&entry.name, entry.is_dir);
    let icon = kind.icon();
    let color = kind.class();

    if entry.is_dir {
        return format!(
            "<li class=\"entry\"><a class=\"entry-link\" href=\"{href}\" title=\"{name}\"><svg class=\"icon {color}\" aria-hidden=\"true\"><use href=\"#{icon}\"></use></svg><span class=\"label\">{name}/</span></a></li>\n"
        );
    }

    let size = human_size(entry.len);
    let bytes = entry.len;
    let mut row = String::with_capacity(320);
    row.push_str(&format!(
        "<li class=\"entry\"><a class=\"entry-link\" href=\"{href}\" title=\"{name}\" data-name=\"{name}\" data-size=\"{bytes}\" data-size-label=\"{size}\" data-icon=\"{icon}\""
    ));
    if let Some(preview) = kind.preview() {
        row.push_str(&format!(
            " data-preview=\"{href}\" data-preview-kind=\"{}\"",
            preview.as_str()
        ));
    }
    row.push_str(&format!(
        "><svg class=\"icon {color}\" aria-hidden=\"true\"><use href=\"#{icon}\"></use></svg><span class=\"label\">{name}</span></a><span class=\"size\">{size}</span><a class=\"dl\" href=\"{href}\" download=\"{name}\" title=\"下载 {name}\" aria-label=\"下载 {name}\"><svg class=\"icon\" aria-hidden=\"true\"><use href=\"#i-download\"></use></svg></a></li>\n"
    ));
    row
}

fn crumbs(dir_path: &str) -> String {
    let parts = segments(dir_path);
    if parts.is_empty() {
        return "<span class=\"crumb current\" aria-current=\"page\">根目录</span>".to_string();
    }

    let mut out = String::with_capacity(parts.len() * 96);
    out.push_str("<a class=\"crumb\" href=\"/\">根目录</a>");
    let mut path = String::new();
    for (index, part) in parts.iter().enumerate() {
        path.push('/');
        path.push_str(part);
        out.push_str("<span class=\"sep\" aria-hidden=\"true\">/</span>");
        if index + 1 == parts.len() {
            out.push_str(&format!(
                "<span class=\"crumb current\" aria-current=\"page\">{}</span>",
                escape_html(part)
            ));
        } else {
            out.push_str(&format!(
                "<a class=\"crumb\" href=\"{}\">{}</a>",
                encode_href(&path),
                escape_html(part)
            ));
        }
    }
    out
}

fn page_title(dir_path: &str) -> String {
    segments(dir_path)
        .last()
        .map(|part| (*part).to_string())
        .unwrap_or_else(|| "根目录".to_string())
}

fn segments(dir_path: &str) -> Vec<&str> {
    dir_path
        .split('/')
        .filter(|part| !part.is_empty())
        .collect()
}

fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if value < 10.0 {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.0} {}", UNITS[unit])
    }
}

// ---------------------------------------------------------------------------
// File kinds: icon, matte accent colour and preview capability
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Dir,
    Text,
    Code,
    Image,
    Video,
    Audio,
    Archive,
    Other,
}

/// How a file can be previewed in the right-hand pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PreviewKind {
    Text,
    Image,
    Video,
    Audio,
}

impl PreviewKind {
    fn as_str(self) -> &'static str {
        match self {
            PreviewKind::Text => "text",
            PreviewKind::Image => "image",
            PreviewKind::Video => "video",
            PreviewKind::Audio => "audio",
        }
    }
}

impl Kind {
    fn of(name: &str, is_dir: bool) -> Kind {
        if is_dir {
            return Kind::Dir;
        }
        // Dot files (`.gitignore`, `.env`) and extension-less files (README,
        // Makefile) are text far more often than not.
        if name.starts_with('.') {
            return Kind::Text;
        }
        let ext = std::path::Path::new(name)
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        match ext.as_str() {
            "" => Kind::Text,
            "txt" | "md" | "markdown" | "log" | "csv" | "tsv" | "json" | "jsonl" | "ndjson"
            | "jsonc" | "hjson" | "xml" | "yaml" | "yml" | "toml" | "ini" | "cfg" | "conf"
            | "env" | "properties" | "rst" | "adoc" | "asciidoc" | "org" | "tex" | "sql"
            | "diff" | "patch" | "lock" | "map" | "plist" | "proto" | "graphql" | "gql"
            | "rules" | "srt" | "vtt" | "http" | "reg" | "ipynb" => Kind::Text,
            "rs" | "go" | "py" | "js" | "mjs" | "cjs" | "ts" | "tsx" | "jsx" | "css" | "scss"
            | "less" | "html" | "htm" | "sh" | "bash" | "zsh" | "fish" | "ps1" | "bat" | "cmd"
            | "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "java" | "kt" | "kts" | "rb" | "php"
            | "lua" | "pl" | "swift" | "m" | "mm" | "cs" | "scala" | "hs" | "ex" | "exs"
            | "clj" | "el" | "lisp" | "scm" | "ml" | "nim" | "cr" | "d" | "zig" | "dart" | "r"
            | "jl" | "groovy" | "erl" | "sv" | "vhd" | "sol" | "tf" | "hcl" | "asm" | "s" | "v"
            | "vb" | "vue" | "svelte" | "nix" | "gradle" | "cmake" | "make" => Kind::Code,
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "svg" | "avif" | "tiff"
            | "tif" => Kind::Image,
            "mp4" | "webm" | "mkv" | "mov" | "avi" | "flv" | "m4v" | "ogv" => Kind::Video,
            "mp3" | "wav" | "flac" | "ogg" | "oga" | "m4a" | "aac" | "opus" => Kind::Audio,
            "zip" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "7z" | "rar" | "zst" | "lz4" => {
                Kind::Archive
            }
            _ => Kind::Other,
        }
    }

    fn preview(self) -> Option<PreviewKind> {
        match self {
            Kind::Text | Kind::Code => Some(PreviewKind::Text),
            Kind::Image => Some(PreviewKind::Image),
            Kind::Video => Some(PreviewKind::Video),
            Kind::Audio => Some(PreviewKind::Audio),
            Kind::Dir | Kind::Archive | Kind::Other => None,
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Kind::Dir => "i-folder",
            Kind::Text => "i-text",
            Kind::Code => "i-code",
            Kind::Image => "i-image",
            Kind::Video => "i-video",
            Kind::Audio => "i-audio",
            Kind::Archive => "i-archive",
            Kind::Other => "i-file",
        }
    }

    fn class(self) -> &'static str {
        match self {
            Kind::Dir => "ico--dir",
            Kind::Text => "ico--text",
            Kind::Code => "ico--code",
            Kind::Image => "ico--image",
            Kind::Video | Kind::Audio => "ico--media",
            Kind::Archive => "ico--archive",
            Kind::Other => "ico--file",
        }
    }
}

// ---------------------------------------------------------------------------
// URL / HTML helpers
// ---------------------------------------------------------------------------

fn encode_href(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for &b in path.as_bytes() {
        match b {
            b'/' | b'-' | b'.' | b'_' | b'~' | b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

fn join_url(dir_path: &str, name: &str) -> String {
    if dir_path.ends_with('/') {
        format!("{}{}", dir_path, name)
    } else {
        format!("{}/{}", dir_path, name)
    }
}

fn parent_of(dir_path: &str) -> Option<&str> {
    let trimmed = dir_path.trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    match trimmed.rfind('/') {
        Some(0) | None => Some("/"),
        Some(i) => Some(&trimmed[..i]),
    }
}

// ---------------------------------------------------------------------------
// Static assets of the styled interface
// ---------------------------------------------------------------------------

const FAVICON: &str = "<link rel=\"icon\" href=\"data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24'%3E%3Crect width='24' height='24' rx='5' fill='%23f4f3ee'/%3E%3Cpath d='M4 8.5A2.5 2.5 0 0 1 6.5 6h3l2 2h6A2.5 2.5 0 0 1 20 10.5v6a2.5 2.5 0 0 1-2.5 2.5h-11A2.5 2.5 0 0 1 4 16.5z' fill='none' stroke='%23a3812f' stroke-width='1.8'/%3E%3C/svg%3E\">\n";

const PANE: &str = r##"<main class="main">
<header class="pane-head">
<svg class="icon pane-icon" aria-hidden="true"><use id="preview-icon" href="#i-eye"></use></svg>
<span class="pane-title" id="preview-name">预览</span>
<span class="pane-meta" id="preview-meta"></span>
<a class="btn" id="preview-download" href="#" download hidden><svg class="icon" aria-hidden="true"><use href="#i-download"></use></svg><span>下载</span></a>
</header>
<div class="pane-body">
<div class="state" id="preview-empty"><svg class="icon" aria-hidden="true"><use href="#i-eye"></use></svg><p>选择文件开始预览</p></div>
<pre class="preview" id="preview-text" tabindex="0" hidden></pre>
<div class="media" id="preview-media" hidden>
<img id="preview-image" alt="" hidden>
<video id="preview-video" controls playsinline preload="metadata" hidden></video>
<audio id="preview-audio" controls preload="metadata" hidden></audio>
</div>
<div class="state" id="preview-other" hidden><svg class="icon" aria-hidden="true"><use id="other-icon" href="#i-file"></use></svg><p id="preview-other-text">该文件类型不支持预览，请下载后查看。</p></div>
<div class="pane-note" id="preview-note" hidden></div>
</div>
</main>
"##;

/// Muted, matte palette built around ink, paper, amber, blue, green and red.
/// Both light and dark variants are provided; nothing is saturated.
const WORKSPACE_CSS: &str = r##"
:root{
  color-scheme:light;
  --bg:#f4f3ee;
  --panel:#fbfaf6;
  --panel-2:#efede5;
  --hover:#eeece3;
  --selected:#eae7dd;
  --line:#e4e1d6;
  --line-strong:#d5d1c4;
  --ink:#23221e;
  --ink-2:#5e5c53;
  --ink-3:#6b6960;
  --amber:#a3812f;
  --blue:#4a6b99;
  --green:#507558;
  --red:#a65a4f;
  --side:300px;
}
@media (prefers-color-scheme:dark){
  :root{
    color-scheme:dark;
    --bg:#141513;
    --panel:#1b1c19;
    --panel-2:#242520;
    --hover:#262722;
    --selected:#2e2f29;
    --line:#2c2d29;
    --line-strong:#3a3b35;
    --ink:#e4e1d8;
    --ink-2:#a7a499;
    --ink-3:#918f84;
    --amber:#c3a260;
    --blue:#8aa4c8;
    --green:#8eb194;
    --red:#c98b80;
  }
}
*,*::before,*::after{box-sizing:border-box}
[hidden]{display:none!important}
html{-webkit-text-size-adjust:100%}
body{margin:0;height:100vh;height:100dvh;display:grid;grid-template-columns:var(--side) minmax(0,1fr);background:var(--bg);color:var(--ink);font:13.5px/1.5 ui-sans-serif,-apple-system,BlinkMacSystemFont,"Segoe UI","PingFang SC","Hiragino Sans GB","Microsoft YaHei",sans-serif;-webkit-font-smoothing:antialiased}
::selection{background:var(--panel-2);color:var(--ink)}
:focus-visible{outline:2px solid var(--blue);outline-offset:2px;border-radius:4px}
.sprite{position:absolute;width:0;height:0;overflow:hidden}
.icon{width:16px;height:16px;fill:none;stroke:currentColor;stroke-width:1.6;stroke-linecap:round;stroke-linejoin:round;flex:none}
.sidebar{display:flex;flex-direction:column;min-height:0;background:var(--panel);border-right:1px solid var(--line)}
.side-head{flex:none;padding:12px 16px 9px;border-bottom:1px solid var(--line)}
.brand{display:flex;align-items:center;gap:8px;font-size:12.5px;font-weight:600;letter-spacing:.05em;line-height:18px;color:var(--ink)}
.brand-icon{width:16px;height:16px;color:var(--amber)}
.crumbs{display:flex;flex-wrap:wrap;align-items:center;gap:2px;margin-top:6px;font-size:11.5px;line-height:18px;color:var(--ink-3)}
.crumb{max-width:9.5em;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;color:var(--ink-2);text-decoration:none;padding:0 2px;border-radius:4px}
a.crumb:hover{color:var(--ink);background:var(--hover)}
.crumb.current{color:var(--ink);font-weight:600}
.sep{color:var(--ink-3);user-select:none}
.list{flex:1;min-height:0;overflow:auto;margin:0;padding:6px 8px 16px;list-style:none}
.entry{display:flex;align-items:center;gap:4px;min-height:34px;padding:0 4px 0 8px;border-radius:7px}
.entry:hover{background:var(--hover)}
.entry.is-active{background:var(--selected)}
.entry-link{display:flex;align-items:center;gap:8px;flex:1;min-width:0;padding:7px 0;color:inherit;text-decoration:none;font-size:13.5px}
.entry-link .label{min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.entry-link:hover .label{text-decoration:underline;text-underline-offset:3px;text-decoration-thickness:1px}
.ico--dir{color:var(--amber)}
.ico--text,.ico--code{color:var(--blue)}
.ico--image{color:var(--green)}
.ico--media{color:var(--red)}
.ico--archive,.ico--file,.ico--up{color:var(--ink-3)}
.size{flex:none;padding-left:6px;color:var(--ink-3);font-size:11px;font-variant-numeric:tabular-nums}
.dl{display:grid;place-items:center;flex:none;width:24px;height:24px;margin-left:2px;border-radius:6px;color:var(--ink-3);opacity:.65}
.dl:hover{opacity:1;color:var(--green);background:var(--panel-2)}
.dl .icon{width:13px;height:13px}
.list-empty{padding:18px 12px;color:var(--ink-3);font-size:12px}
.main{display:flex;flex-direction:column;min-width:0;min-height:0;background:var(--bg)}
.pane-head{display:flex;align-items:center;gap:10px;flex:none;height:64px;padding:0 20px;border-bottom:1px solid var(--line);background:var(--panel)}
.pane-icon{width:16px;height:16px;color:var(--ink-3)}
.pane-title{min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;font-size:13.5px;font-weight:600;color:var(--ink)}
.pane-meta{flex:none;font-size:11.5px;color:var(--ink-3);font-variant-numeric:tabular-nums}
.btn{display:inline-flex;align-items:center;gap:5px;flex:none;height:28px;margin-left:auto;padding:0 10px;border:1px solid var(--line-strong);border-radius:7px;background:transparent;color:var(--ink-2);font:inherit;font-size:12px;line-height:1;text-decoration:none;cursor:pointer;transition:background-color .12s,color .12s,border-color .12s}
.btn .icon{width:13px;height:13px}
.btn:hover{color:var(--green);border-color:var(--green);background:var(--panel-2)}
.pane-body{display:flex;flex-direction:column;flex:1;min-height:0;background:var(--bg)}
.preview{flex:1 1 auto;min-height:0;margin:0;padding:20px 24px 28px;overflow:auto;background:var(--bg);color:var(--ink);font:13px/1.75 ui-monospace,SFMono-Regular,Menlo,Consolas,"Liberation Mono",monospace;white-space:pre-wrap;overflow-wrap:anywhere;tab-size:4}
.preview.is-loading{color:var(--ink-3);font-family:inherit;font-size:13px}
.preview.is-error{color:var(--red);font-family:inherit;font-size:13px}
.media{display:flex;align-items:center;justify-content:center;flex:1 1 auto;min-width:0;min-height:0;overflow:auto;padding:20px 24px;background:var(--bg)}
.media img,.media video{display:block;flex:none;max-width:100%;max-height:100%;width:auto;height:auto;border-radius:6px;background:var(--panel-2)}
.media audio{display:block;flex:none;width:100%;max-width:560px}
.state{display:flex;flex-direction:column;align-items:center;gap:10px;margin:auto;padding:32px;color:var(--ink-3);font-size:13px;text-align:center}
.state .icon{width:26px;height:26px;stroke-width:1.3}
.state p{margin:0}
.pane-note{flex:none;padding:8px 20px;border-top:1px solid var(--line);background:var(--panel);color:var(--ink-3);font-size:11.5px}
@media (max-width:760px){
  body{grid-template-columns:1fr;grid-template-rows:minmax(0,44vh) minmax(0,1fr)}
  .sidebar{border-right:0;border-bottom:1px solid var(--line)}
  .side-head{padding:10px 14px 8px}
  .pane-head{height:56px;padding:0 14px}
  .pane-meta{display:none}
  .preview{padding:16px 16px 24px;font-size:12.5px}
  .media{padding:14px}
  .state{padding:20px}
}
@media (prefers-reduced-motion:reduce){*{transition:none!important}}
"##;

const SPRITE: &str = r##"<svg class="sprite" aria-hidden="true" focusable="false">
<symbol id="i-folder" viewBox="0 0 24 24"><path d="M3 7.5A2.5 2.5 0 0 1 5.5 5h3.2a2 2 0 0 1 1.6.8L11.5 7h7A2.5 2.5 0 0 1 21 9.5v7a2.5 2.5 0 0 1-2.5 2.5h-13A2.5 2.5 0 0 1 3 16.5z"/></symbol>
<symbol id="i-up" viewBox="0 0 24 24"><path d="M12 19V5"/><path d="m6 11 6-6 6 6"/></symbol>
<symbol id="i-file" viewBox="0 0 24 24"><path d="M6.5 3.5h6.7l5.3 5.2v11.8h-12z"/><path d="M13.2 3.5v5.2h5.3"/></symbol>
<symbol id="i-text" viewBox="0 0 24 24"><path d="M6.5 3.5h6.7l5.3 5.2v11.8h-12z"/><path d="M9 12.5h6M9 16h4"/></symbol>
<symbol id="i-code" viewBox="0 0 24 24"><rect x="3.5" y="4.5" width="17" height="15" rx="2.5"/><path d="m9.5 9.5-3 2.5 3 2.5M14.5 9.5l3 2.5-3 2.5"/></symbol>
<symbol id="i-image" viewBox="0 0 24 24"><rect x="3.5" y="5" width="17" height="14" rx="2"/><circle cx="9" cy="10" r="1.4"/><path d="m5.5 17.5 4.5-4.2 3.4 3.1 2.4-2.1 3.7 3.2"/></symbol>
<symbol id="i-video" viewBox="0 0 24 24"><rect x="3" y="5.5" width="18" height="13" rx="2"/><path d="M7.5 5.5v13M16.5 5.5v13M3 9.5h4.5M3 14.5h4.5M16.5 9.5H21M16.5 14.5H21"/></symbol>
<symbol id="i-audio" viewBox="0 0 24 24"><path d="M9 17.5V6.5l9-2v11"/><circle cx="6.5" cy="18" r="2.5"/><circle cx="15.5" cy="15.5" r="2.5"/></symbol>
<symbol id="i-archive" viewBox="0 0 24 24"><path d="M4 8h16v11.5H4z"/><path d="M3 4.5h18V8H3z"/><path d="M10 12h4"/></symbol>
<symbol id="i-eye" viewBox="0 0 24 24"><path d="M2.5 12S6 6 12 6s9.5 6 9.5 6-3.5 6-9.5 6-9.5-6-9.5-6z"/><circle cx="12" cy="12" r="2.5"/></symbol>
<symbol id="i-download" viewBox="0 0 24 24"><path d="M12 4v10"/><path d="m8 10.5 4 4 4-4"/><path d="M5 19h14"/></symbol>
</svg>
"##;

const WORKSPACE_JS: &str = r##"
(() => {
  "use strict";
  const nameEl = document.getElementById("preview-name");
  const metaEl = document.getElementById("preview-meta");
  const iconUse = document.getElementById("preview-icon");
  const downloadEl = document.getElementById("preview-download");
  const emptyEl = document.getElementById("preview-empty");
  const textEl = document.getElementById("preview-text");
  const mediaEl = document.getElementById("preview-media");
  const imageEl = document.getElementById("preview-image");
  const videoEl = document.getElementById("preview-video");
  const audioEl = document.getElementById("preview-audio");
  const otherEl = document.getElementById("preview-other");
  const otherIcon = document.getElementById("other-icon");
  const otherText = document.getElementById("preview-other-text");
  const noteEl = document.getElementById("preview-note");
  const LIMIT = 256 * 1024;
  const UNSUPPORTED = "该文件类型不支持预览，请下载后查看。";
  let ticket = 0;

  const show = (target) => {
    emptyEl.hidden = target !== emptyEl;
    textEl.hidden = target !== textEl;
    mediaEl.hidden = target !== mediaEl;
    otherEl.hidden = target !== otherEl;
  };

  const showOther = (message) => {
    show(otherEl);
    otherText.textContent = message;
  };

  const setNote = (message) => {
    noteEl.textContent = message;
    noteEl.hidden = message.length === 0;
  };

  // Stop playback and drop pending requests, so switching entries never
  // leaves audio or video running in the background.
  const resetMedia = () => {
    imageEl.hidden = true;
    videoEl.hidden = true;
    audioEl.hidden = true;
    imageEl.onerror = null;
    videoEl.onerror = null;
    audioEl.onerror = null;
    imageEl.removeAttribute("src");
    imageEl.alt = "";
    for (const el of [videoEl, audioEl]) {
      el.pause();
      el.removeAttribute("src");
      el.load();
    }
  };

  const loadText = async (url, size, id) => {
    show(textEl);
    textEl.className = "preview is-loading";
    textEl.textContent = "读取中…";
    try {
      const options = { cache: "no-store" };
      if (size > LIMIT) {
        options.headers = { Range: "bytes=0-" + (LIMIT - 1) };
      }
      const response = await fetch(url, options);
      if (id !== ticket) {
        return;
      }
      if (response.status === 416) {
        textEl.className = "preview";
        textEl.textContent = "（空文件）";
        return;
      }
      if (!response.ok) {
        throw new Error("HTTP " + response.status);
      }
      const text = await response.text();
      if (id !== ticket) {
        return;
      }
      textEl.className = "preview";
      textEl.textContent = text.length > 0 ? text : "（空文件）";
      if (size > LIMIT) {
        setNote("文件较大，仅显示前 256 KB；完整内容请下载查看。");
      } else if (text.indexOf("\uFFFD") !== -1) {
        setNote("内容可能不是 UTF-8 文本，显示结果可能有乱码。");
      }
      textEl.scrollTop = 0;
    } catch (error) {
      if (id !== ticket) {
        return;
      }
      textEl.className = "preview is-error";
      textEl.textContent =
        "预览失败：" + (error && error.message ? error.message : "无法读取文件");
      setNote("可以尝试下载该文件。");
    }
  };

  const loadMedia = (kind, url) => {
    const element =
      kind === "image" ? imageEl : kind === "video" ? videoEl : audioEl;
    const id = ticket;
    element.onerror = () => {
      if (id !== ticket || element.hidden) {
        return;
      }
      resetMedia();
      showOther(
        kind === "image"
          ? "无法显示该图片，文件格式可能不受支持；请下载后查看。"
          : kind === "video"
            ? "无法播放该视频，文件编码可能不受支持；请下载后查看。"
            : "无法播放该音频，文件编码可能不受支持；请下载后查看。"
      );
    };
    element.hidden = false;
    element.src = url;
    show(mediaEl);
    if (kind !== "image") {
      element.load();
    }
  };

  const select = (link) => {
    const row = link.closest(".entry");
    const name = link.dataset.name || "";
    const icon = link.dataset.icon || "i-file";
    ticket += 1;
    resetMedia();

    document.querySelectorAll(".entry.is-active").forEach((entry) => {
      entry.classList.remove("is-active");
    });
    if (row) {
      row.classList.add("is-active");
    }

    nameEl.textContent = name;
    nameEl.title = name;
    metaEl.textContent = link.dataset.sizeLabel || "";
    iconUse.setAttribute("href", "#" + icon);
    otherIcon.setAttribute("href", "#" + icon);
    downloadEl.href = link.getAttribute("href");
    downloadEl.setAttribute("download", name);
    downloadEl.hidden = false;
    setNote("");

    const preview = link.dataset.preview;
    if (typeof preview === "string") {
      const kind = link.dataset.previewKind || "text";
      if (kind === "text") {
        loadText(preview, Number(link.dataset.size) || 0, ticket);
      } else {
        loadMedia(kind, preview);
      }
    } else {
      showOther(UNSUPPORTED);
    }
  };

  document.addEventListener("click", (event) => {
    const target = event.target;
    if (!(target instanceof Element)) {
      return;
    }
    const link = target.closest("a[data-name]");
    if (
      !link ||
      event.button !== 0 ||
      event.metaKey ||
      event.ctrlKey ||
      event.shiftKey ||
      event.altKey
    ) {
      return;
    }
    event.preventDefault();
    select(link);
  });
})();
"##;

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, is_dir: bool, len: u64) -> Entry {
        Entry {
            name: name.to_string(),
            is_dir,
            len,
        }
    }

    #[test]
    fn simple_listing_matches_the_legacy_format() {
        let html = content(
            "/sub",
            vec![entry("a.txt", false, 5), entry("dir", true, 0)],
            Ui::Simple,
        );
        assert_eq!(
            html,
            "<a href=\"/\">../</a><br>\
             <a href=\"/sub/dir\">/dir/</a><br>\
             <a href=\"/sub/a.txt\">a.txt</a><br>"
        );
    }

    #[test]
    fn styled_listing_is_a_two_pane_document() {
        let html = content(
            "/",
            vec![
                entry("a\"<b>.txt", false, 12),
                entry("raw.bin", false, 3),
                entry("dir", true, 0),
            ],
            Ui::Styled,
        );
        assert!(html.starts_with("<!DOCTYPE html>"), "{html}");
        assert!(
            html.contains("<title>根目录 · sfileserver</title>"),
            "{html}"
        );
        assert!(html.contains("class=\"sidebar\""), "{html}");
        assert!(html.contains("id=\"preview-text\""), "{html}");
        assert!(html.contains("a&quot;&lt;b&gt;.txt"), "{html}");
        assert!(html.contains("data-preview=\"/a%22%3Cb%3E.txt\""), "{html}");
        assert!(html.contains("download=\"a&quot;&lt;b&gt;.txt\""), "{html}");
        assert!(html.contains("download=\"raw.bin\""), "{html}");
        assert!(!html.contains("data-preview=\"/raw.bin\""), "{html}");
        assert!(!html.contains("title=\"上级目录\""), "root has no parent");
    }

    #[test]
    fn styled_listing_has_parent_link_outside_the_root() {
        let html = content("/sub", vec![entry("inner.txt", false, 6)], Ui::Styled);
        assert!(html.contains("href=\"/\" title=\"上级目录\""), "{html}");
        assert!(html.contains(">../</span></a>"), "{html}");
    }

    #[test]
    fn breadcrumb_links_every_ancestor() {
        let html = crumbs("/docs/notes");
        assert!(html.contains("href=\"/\">根目录</a>"), "{html}");
        assert!(html.contains("href=\"/docs\">docs</a>"), "{html}");
        assert!(html.contains(">notes</span>"), "{html}");
    }

    #[test]
    fn every_previewable_kind_names_its_preview_surface() {
        for name in [
            "readme",
            "Cargo.lock",
            "notes.md",
            "main.rs",
            "data.json",
            "main.tf",
            ".gitignore",
        ] {
            assert_eq!(
                Kind::of(name, false).preview(),
                Some(PreviewKind::Text),
                "{name}"
            );
        }
        for (name, expected) in [
            ("photo.png", PreviewKind::Image),
            ("photo.PNG", PreviewKind::Image),
            ("clip.mp4", PreviewKind::Video),
            ("show.webm", PreviewKind::Video),
            ("podcast.mp3", PreviewKind::Audio),
            ("voice.m4a", PreviewKind::Audio),
        ] {
            assert_eq!(Kind::of(name, false).preview(), Some(expected), "{name}");
        }
        for name in ["bundle.zip", "raw.bin"] {
            assert_eq!(Kind::of(name, false).preview(), None, "{name}");
        }
        assert_eq!(Kind::of("folder", true).preview(), None);
    }

    #[test]
    fn styled_listing_marks_preview_kind_and_ships_media_surfaces() {
        let html = content(
            "/",
            vec![
                entry("photo.png", false, 10),
                entry("clip.mp4", false, 20),
                entry("podcast.mp3", false, 30),
                entry("bundle.zip", false, 40),
            ],
            Ui::Styled,
        );
        assert!(
            html.contains("data-preview=\"/photo.png\" data-preview-kind=\"image\""),
            "{html}"
        );
        assert!(
            html.contains("data-preview=\"/clip.mp4\" data-preview-kind=\"video\""),
            "{html}"
        );
        assert!(
            html.contains("data-preview=\"/podcast.mp3\" data-preview-kind=\"audio\""),
            "{html}"
        );
        assert!(!html.contains("data-preview=\"/bundle.zip\""), "{html}");
        assert!(html.contains("data-icon=\"i-video\""), "{html}");
        assert!(html.contains("data-icon=\"i-audio\""), "{html}");
        for id in ["preview-image", "preview-video", "preview-audio"] {
            assert!(html.contains(&format!("id=\"{id}\"")), "{html}");
        }
    }

    #[test]
    fn human_size_is_compact() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(999), "999 B");
        assert_eq!(human_size(1024), "1.0 KB");
        assert_eq!(human_size(1536 * 1024), "1.5 MB");
        assert_eq!(human_size(100 * 1024), "100 KB");
    }

    #[test]
    fn empty_directory_shows_an_empty_state() {
        let html = content("/", vec![], Ui::Styled);
        assert!(html.contains("空目录"), "{html}");
        assert!(html.contains("选择文件开始预览"), "{html}");

        let nested = content("/sub", vec![], Ui::Styled);
        assert!(nested.contains("title=\"上级目录\""), "{nested}");
        assert!(nested.contains("空目录"), "{nested}");
    }
}
