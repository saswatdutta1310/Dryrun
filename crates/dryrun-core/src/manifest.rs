use std::fs::{self, File, Metadata};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::UNIX_EPOCH;

use dryrun_api::{Error, RelPath};
use xxhash_rust::xxh3::Xxh3;

use crate::jail::RootJail;
use crate::policy::{IgnoreRules, is_sensitive_path};

/// Files larger than 500 MiB use a sampled XXH3-128 hash.
pub const SAMPLED_HASH_THRESHOLD_BYTES: u64 = 500 * 1024 * 1024;
const SAMPLE_WINDOW_BYTES: usize = 64 * 1024;
const STREAM_BUFFER_BYTES: usize = 64 * 1024;

/// Kind of filesystem entry recorded in the manifest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EntryKind {
    File,
    Dir,
    Symlink,
}

impl EntryKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Dir => "dir",
            Self::Symlink => "symlink",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, Error> {
        match raw {
            "file" => Ok(Self::File),
            "dir" => Ok(Self::Dir),
            "symlink" => Ok(Self::Symlink),
            other => Err(Error::Engine {
                path: None,
                message: format!("unknown manifest entry kind `{other}`"),
            }),
        }
    }
}

/// Scanned filesystem entry with metadata and XXH3-128 hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestEntry {
    pub rel_path: RelPath,
    pub entry_kind: EntryKind,
    pub size: u64,
    pub mtime_ns: i64,
    pub mode: Option<u32>,
    pub xxh3_128: Option<[u8; 16]>,
    pub is_sampled: bool,
}

/// Scans `root` into a sorted list of [`ManifestEntry`] values using the 500 MiB threshold.
pub fn scan_directory(root: &Path) -> Result<Vec<ManifestEntry>, Error> {
    scan_directory_with_threshold(root, SAMPLED_HASH_THRESHOLD_BYTES)
}

/// Scans `root` into a sorted list of [`ManifestEntry`] values using a custom sampling threshold.
pub fn scan_directory_with_threshold(
    root: &Path,
    sampled_threshold: u64,
) -> Result<Vec<ManifestEntry>, Error> {
    let jail = RootJail::new(root)?;
    let ignore_rules = IgnoreRules::from_root(jail.root())?;
    let mut entries = Vec::new();
    scan_dir_recursive(
        jail.root(),
        None,
        sampled_threshold,
        &ignore_rules,
        &mut entries,
    )?;
    Ok(entries)
}

fn scan_dir_recursive(
    dir_path: &Path,
    prefix: Option<&RelPath>,
    sampled_threshold: u64,
    ignore_rules: &IgnoreRules,
    out: &mut Vec<ManifestEntry>,
) -> Result<(), Error> {
    let read_dir = fs::read_dir(dir_path).map_err(|e| Error::Engine {
        path: prefix.cloned(),
        message: format!("failed to read directory `{}`: {e}", dir_path.display()),
    })?;

    let mut children = Vec::new();
    for item in read_dir {
        let entry = item.map_err(|e| Error::Engine {
            path: prefix.cloned(),
            message: format!(
                "failed to read directory entry in `{}`: {e}",
                dir_path.display()
            ),
        })?;
        children.push(entry);
    }
    children.sort_by_key(|e| e.file_name());

    for child in children {
        let file_name = child.file_name();
        let name = file_name.to_str().ok_or_else(|| Error::Engine {
            path: prefix.cloned(),
            message: format!("non-UTF-8 file name in `{}`", dir_path.display()),
        })?;

        let rel_str = match prefix {
            Some(p) => format!("{p}/{name}"),
            None => name.to_owned(),
        };
        let rel = RelPath::new(rel_str)?;

        if is_sensitive_path(&rel) || ignore_rules.is_ignored(&rel) {
            continue;
        }

        let child_path = child.path();
        let meta = fs::symlink_metadata(&child_path).map_err(|e| Error::Engine {
            path: Some(rel.clone()),
            message: format!("failed to read metadata for `{rel}`: {e}"),
        })?;

        let mtime_ns = modified_nanos(&meta, &rel)?;
        let mode = unix_mode(&meta);

        if meta.file_type().is_symlink() {
            out.push(ManifestEntry {
                rel_path: rel,
                entry_kind: EntryKind::Symlink,
                size: meta.len(),
                mtime_ns,
                mode,
                xxh3_128: None,
                is_sampled: false,
            });
        } else if meta.is_dir() {
            out.push(ManifestEntry {
                rel_path: rel.clone(),
                entry_kind: EntryKind::Dir,
                size: 0,
                mtime_ns,
                mode,
                xxh3_128: None,
                is_sampled: false,
            });
            scan_dir_recursive(
                &child_path,
                Some(&rel),
                sampled_threshold,
                ignore_rules,
                out,
            )?;
        } else {
            let size = meta.len();
            let (hash, is_sampled) = hash_file(&child_path, &rel, size, sampled_threshold)?;
            out.push(ManifestEntry {
                rel_path: rel,
                entry_kind: EntryKind::File,
                size,
                mtime_ns,
                mode,
                xxh3_128: Some(hash),
                is_sampled,
            });
        }
    }

    Ok(())
}

fn hash_file(
    path: &Path,
    rel: &RelPath,
    size: u64,
    sampled_threshold: u64,
) -> Result<([u8; 16], bool), Error> {
    let mut file = File::open(path).map_err(|e| Error::Engine {
        path: Some(rel.clone()),
        message: format!("unreadable file `{rel}`: {e}"),
    })?;
    let (hash, is_sampled) = hash_open_file_with_size(&mut file, rel, size, sampled_threshold)?;
    Ok((hash, is_sampled))
}

/// Re-hashes an already-open file handle from offset 0 using `sampled_threshold`.
pub(crate) fn hash_open_file(
    file: &mut File,
    rel: &RelPath,
    sampled_threshold: u64,
) -> Result<(u64, [u8; 16], bool), Error> {
    let size = file
        .metadata()
        .map_err(|e| Error::Engine {
            path: Some(rel.clone()),
            message: format!("failed to stat held file `{rel}`: {e}"),
        })?
        .len();
    file.seek(SeekFrom::Start(0)).map_err(|e| Error::Engine {
        path: Some(rel.clone()),
        message: format!("failed to seek held file `{rel}`: {e}"),
    })?;
    let (hash, is_sampled) = hash_open_file_with_size(file, rel, size, sampled_threshold)?;
    Ok((size, hash, is_sampled))
}

fn hash_open_file_with_size(
    file: &mut File,
    rel: &RelPath,
    size: u64,
    sampled_threshold: u64,
) -> Result<([u8; 16], bool), Error> {
    if size > sampled_threshold {
        let hash = hash_sampled(file, size, rel)?;
        return Ok((hash, true));
    }

    let mut hasher = Xxh3::new();
    let mut buf = [0u8; STREAM_BUFFER_BYTES];
    loop {
        let read = file.read(&mut buf).map_err(|e| Error::Engine {
            path: Some(rel.clone()),
            message: format!("failed to read `{rel}`: {e}"),
        })?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }

    Ok((hasher.digest128().to_le_bytes(), false))
}

fn hash_sampled(file: &mut File, size: u64, rel: &RelPath) -> Result<[u8; 16], Error> {
    let mut hasher = Xxh3::new();
    hasher.update(&size.to_le_bytes());

    let window_u64 = u64::try_from(SAMPLE_WINDOW_BYTES).unwrap_or(u64::MAX);
    let mid_offset = (size / 2).saturating_sub(window_u64 / 2);
    let tail_offset = size.saturating_sub(window_u64);

    let mut buf = vec![0u8; SAMPLE_WINDOW_BYTES];
    for offset in [0u64, mid_offset, tail_offset] {
        file.seek(SeekFrom::Start(offset))
            .map_err(|e| Error::Engine {
                path: Some(rel.clone()),
                message: format!("failed to seek `{rel}` at offset {offset}: {e}"),
            })?;
        let to_read = usize::try_from((size - offset).min(window_u64)).unwrap_or(0);
        if to_read > 0 {
            file.read_exact(&mut buf[..to_read])
                .map_err(|e| Error::Engine {
                    path: Some(rel.clone()),
                    message: format!("failed to read sample from `{rel}`: {e}"),
                })?;
            hasher.update(&offset.to_le_bytes());
            hasher.update(&buf[..to_read]);
        }
    }

    Ok(hasher.digest128().to_le_bytes())
}

fn modified_nanos(meta: &Metadata, rel: &RelPath) -> Result<i64, Error> {
    let modified = meta.modified().map_err(|e| Error::Engine {
        path: Some(rel.clone()),
        message: format!("failed to read mtime for `{rel}`: {e}"),
    })?;
    let nanos = modified
        .duration_since(UNIX_EPOCH)
        .map_err(|e| Error::Engine {
            path: Some(rel.clone()),
            message: format!("mtime before unix epoch for `{rel}`: {e}"),
        })?
        .as_nanos();
    i64::try_from(nanos).map_err(|_| Error::Engine {
        path: Some(rel.clone()),
        message: format!("mtime overflow for `{rel}`"),
    })
}

fn unix_mode(meta: &Metadata) -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        Some(meta.permissions().mode())
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{
        EntryKind, SAMPLED_HASH_THRESHOLD_BYTES, scan_directory, scan_directory_with_threshold,
    };
    use tempfile::TempDir;
    use xxhash_rust::xxh3::xxh3_128;

    #[test]
    fn scans_files_dirs_with_xxh3_128_and_skips_sensitive_entries() {
        let workspace = TempDir::new().unwrap_or_else(|e| panic!("workspace: {e}"));
        std::fs::create_dir_all(workspace.path().join("src"))
            .unwrap_or_else(|e| panic!("mkdir src: {e}"));
        std::fs::write(workspace.path().join("src/main.rs"), b"fn main() {}")
            .unwrap_or_else(|e| panic!("write main.rs: {e}"));
        std::fs::write(workspace.path().join(".env"), b"SECRET=1")
            .unwrap_or_else(|e| panic!("write .env: {e}"));
        std::fs::create_dir_all(workspace.path().join(".git/hooks"))
            .unwrap_or_else(|e| panic!("mkdir hooks: {e}"));
        std::fs::write(workspace.path().join(".git/hooks/pre-commit"), b"#!/bin/sh")
            .unwrap_or_else(|e| panic!("write hook: {e}"));

        let entries = scan_directory(workspace.path()).unwrap_or_else(|e| panic!("scan: {e}"));
        let paths: Vec<&str> = entries.iter().map(|e| e.rel_path.as_str()).collect();
        assert_eq!(paths, vec!["src", "src/main.rs"]);

        let main_entry = &entries[1];
        assert_eq!(main_entry.entry_kind, EntryKind::File);
        assert_eq!(main_entry.size, 12);
        assert!(!main_entry.is_sampled);
        assert_eq!(
            main_entry.xxh3_128,
            Some(xxh3_128(b"fn main() {}").to_le_bytes())
        );
        assert_eq!(SAMPLED_HASH_THRESHOLD_BYTES, 500 * 1024 * 1024);
    }

    #[test]
    fn skips_git_node_modules_target_and_dryrunignore_patterns() {
        let workspace = TempDir::new().unwrap_or_else(|e| panic!("workspace: {e}"));
        std::fs::write(
            workspace.path().join(".dryrunignore"),
            b"# comment\ndist/\n*.log\n/docs/generated\n",
        )
        .unwrap_or_else(|e| panic!("write .dryrunignore: {e}"));

        for dir in [
            ".git/objects",
            "node_modules/pkg",
            "target/debug",
            "dist",
            "docs/generated",
            "src",
        ] {
            std::fs::create_dir_all(workspace.path().join(dir))
                .unwrap_or_else(|e| panic!("mkdir {dir}: {e}"));
        }
        std::fs::write(workspace.path().join(".git/HEAD"), b"ref: main")
            .unwrap_or_else(|e| panic!("write HEAD: {e}"));
        std::fs::write(
            workspace.path().join("node_modules/pkg/index.js"),
            b"module.exports = {};",
        )
        .unwrap_or_else(|e| panic!("write node_modules: {e}"));
        std::fs::write(workspace.path().join("target/debug/app"), b"bin")
            .unwrap_or_else(|e| panic!("write target: {e}"));
        std::fs::write(workspace.path().join("dist/bundle.js"), b"bundle")
            .unwrap_or_else(|e| panic!("write dist: {e}"));
        std::fs::write(workspace.path().join("docs/generated/api.md"), b"# api")
            .unwrap_or_else(|e| panic!("write generated: {e}"));
        std::fs::write(workspace.path().join("src/debug.log"), b"log")
            .unwrap_or_else(|e| panic!("write log: {e}"));
        std::fs::write(workspace.path().join("src/lib.rs"), b"pub fn ok() {}")
            .unwrap_or_else(|e| panic!("write lib.rs: {e}"));

        let entries = scan_directory(workspace.path()).unwrap_or_else(|e| panic!("scan: {e}"));
        let paths: Vec<&str> = entries.iter().map(|e| e.rel_path.as_str()).collect();
        assert_eq!(paths, vec![".dryrunignore", "docs", "src", "src/lib.rs"]);
    }

    #[test]
    fn marks_large_files_as_sampled_hash() {
        let workspace = TempDir::new().unwrap_or_else(|e| panic!("workspace: {e}"));
        let data = vec![b'a'; 1024];
        std::fs::write(workspace.path().join("big.bin"), &data)
            .unwrap_or_else(|e| panic!("write big.bin: {e}"));

        let entries = scan_directory_with_threshold(workspace.path(), 512)
            .unwrap_or_else(|e| panic!("scan: {e}"));
        assert_eq!(entries.len(), 1);
        assert!(entries[0].is_sampled);
        assert_eq!(entries[0].size, 1024);
        assert!(entries[0].xxh3_128.is_some());
    }

    #[cfg(unix)]
    #[test]
    fn reports_unreadable_files_instead_of_skipping_silently() {
        use std::os::unix::fs::PermissionsExt;

        // Skip when running as root (uid 0 ignores chmod 0o000).
        if std::fs::read_to_string("/proc/self/status")
            .ok()
            .is_some_and(|s| s.contains("Uid:\t0\t"))
        {
            return;
        }

        let workspace = TempDir::new().unwrap_or_else(|e| panic!("workspace: {e}"));
        let secret = workspace.path().join("locked.txt");
        std::fs::write(&secret, b"locked").unwrap_or_else(|e| panic!("write: {e}"));
        std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o000))
            .unwrap_or_else(|e| panic!("chmod: {e}"));

        let result = scan_directory(workspace.path());
        // Restore permissions so TempDir cleanup succeeds cleanly.
        let _ = std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o600));

        assert!(
            result.is_err(),
            "expected unreadable file to return an error"
        );
        if let Err(err) = result {
            assert_eq!(err.path(), Some("locked.txt"));
        }
    }
}
