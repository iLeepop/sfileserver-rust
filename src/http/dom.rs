use crate::io::Entry;

fn encode_href(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for &b in path.as_bytes() {
        match b {
            b'/' | b'-' | b'.' | b'_' | b'~' | b'0'..=b'9' |
                b'a'..=b'z' | b'A'..=b'Z' => {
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

pub fn content(dir_path: &str, mut entries: Vec<Entry>) -> String {
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.cmp(&b.name)));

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
