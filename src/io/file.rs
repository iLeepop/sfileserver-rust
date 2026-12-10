use std::path::{Path, PathBuf};
use std::sync::OnceLock;

static ROOT: OnceLock<Option<PathBuf>> = OnceLock::new();

pub struct Entry {
    pub name: String,
    pub is_dir: bool,
}

pub enum Resource {
    File { file: std::fs::File, len: u64 },
    Dir(Vec<Entry>),
    NotFound,
}

pub fn load(url_path: &str) -> Resource {
    let Some(real) = resolve(url_path) else {
        return Resource::NotFound;
    };

    let Ok(file) = std::fs::File::open(&real) else {
        return Resource::NotFound;
    };
    let Ok(meta) = file.metadata() else {
        return Resource::NotFound;
    };
    if meta.is_dir() {
        return Resource::Dir(read_entries(&real));
    }
    Resource::File { file, len: meta.len() }
}

fn read_entries(dir: &Path) -> Vec<Entry> {
    let mut entries = Vec::new();
    let Ok(list) = std::fs::read_dir(dir) else {
        return entries;
    };
    for entry in list.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        entries.push(Entry {
            name,
            is_dir: file_type.is_dir(),
        });
    }
    entries
}

pub fn set_root(dir: &str) -> std::io::Result<PathBuf> {
    let path = std::fs::canonicalize(dir)?;
    if !path.is_dir() {
        return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "root is not a directory",
                    ));
    }
    if ROOT.set(Some(path.clone())).is_err() {
        return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists, 
                "root already set",
                ));
    }
    Ok(path)
}

fn root() -> Option<&'static Path> {
    ROOT.get_or_init(|| std::env::current_dir().ok()?.canonicalize().ok()).as_deref()
}

fn resolve(path: &str) -> Option<PathBuf> {
    let root = root()?;
    let candidate = root.join(path.trim_start_matches("/"));
    let real = candidate.canonicalize().ok()?;
    if real.starts_with(root) {
        Some(real)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_load_file() {
        match load("/src/io/test") {
            Resource::File {len, .. } => {
                assert_eq!(len, b"This file is a test file for io".len() as u64)
            }
            _ => panic!("expected a file"),
        }
    }

    #[test]
    fn test_load_dir() {
        match load("/src/io") {
            Resource::Dir(entries) => {
                assert!(!entries.is_empty());
                assert!(entries.iter().any(|e| e.name == "file.rs"));
            }
            _ => panic!("expected a directory"),
        }
    }

    #[test]
    fn test_traversal_is_blocked() {
        assert!(matches!(load("/../../../../etc/passwd"), Resource::NotFound));
    }
}
