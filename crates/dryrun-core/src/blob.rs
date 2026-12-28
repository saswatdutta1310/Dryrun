use std::fmt;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use dryrun_api::Error;
use xxhash_rust::xxh3::{Xxh3, xxh3_128};

const BLOBS_DIR_NAME: &str = "blobs";
const STREAM_BUF_BYTES: usize = 64 * 1024;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// XXH3-128 content hash identifying an immutable blob.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BlobHash([u8; 16]);

impl BlobHash {
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }

    #[must_use]
    pub fn to_hex(&self) -> String {
        let mut out = String::with_capacity(32);
        for byte in self.0 {
            out.push(hex_nibble(byte >> 4));
            out.push(hex_nibble(byte & 0x0f));
        }
        out
    }
}

impl fmt::Display for BlobHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

const fn hex_nibble(nibble: u8) -> char {
    match nibble {
        0..=9 => (b'0' + nibble) as char,
        10..=15 => (b'a' + (nibble - 10)) as char,
        _ => '0',
    }
}

/// Content-addressed store for immutable file blobs.
#[derive(Debug, Clone)]
pub struct BlobStore {
    root: PathBuf,
}

impl BlobStore {
    /// Initializes the blob directory inside `data_dir`.
    pub fn new(data_dir: &Path) -> Result<Self, Error> {
        let root = data_dir.join(BLOBS_DIR_NAME);
        fs::create_dir_all(&root).map_err(|e| Error::Engine {
            path: None,
            message: format!("failed to create blob directory `{}`: {e}", root.display()),
        })?;
        Ok(Self { root })
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    #[must_use]
    pub fn blob_path(&self, hash: &BlobHash) -> PathBuf {
        let hex = hash.to_hex();
        self.root.join(&hex[..2]).join(&hex[2..])
    }

    #[must_use]
    pub fn exists(&self, hash: &BlobHash) -> bool {
        self.blob_path(hash).is_file()
    }

    /// Stores `data` as an immutable blob, returning its [`BlobHash`].
    pub fn put_bytes(&self, data: &[u8]) -> Result<BlobHash, Error> {
        let hash = BlobHash::from_bytes(xxh3_128(data).to_le_bytes());
        let dest = self.blob_path(&hash);
        if dest.is_file() {
            return Ok(hash);
        }

        let tmp = self.temp_path();
        {
            let mut file = File::create(&tmp).map_err(|e| Error::Engine {
                path: None,
                message: format!("failed to create temp blob `{}`: {e}", tmp.display()),
            })?;
            file.write_all(data).map_err(|e| Error::Engine {
                path: None,
                message: format!("failed to write temp blob `{}`: {e}", tmp.display()),
            })?;
            file.sync_all().map_err(|e| Error::Engine {
                path: None,
                message: format!("failed to sync temp blob `{}`: {e}", tmp.display()),
            })?;
        }

        self.finalize_blob(&tmp, &dest)?;
        Ok(hash)
    }

    /// Copies `src` into the blob store using `reflink_copy::reflink_or_copy`.
    pub fn put_file(&self, src: &Path) -> Result<BlobHash, Error> {
        let hash = hash_file_full(src)?;
        let dest = self.blob_path(&hash);
        if dest.is_file() {
            return Ok(hash);
        }

        let tmp = self.temp_path();
        if let Err(e) = reflink_copy::reflink_or_copy(src, &tmp) {
            let _ = fs::remove_file(&tmp);
            return Err(Error::Engine {
                path: None,
                message: format!("failed to copy `{}` into blob store: {e}", src.display()),
            });
        }

        self.finalize_blob(&tmp, &dest)?;
        Ok(hash)
    }

    /// Reads the raw bytes of the blob identified by `hash`.
    pub fn get(&self, hash: &BlobHash) -> Result<Vec<u8>, Error> {
        let path = self.blob_path(hash);
        fs::read(&path).map_err(|e| Error::Engine {
            path: None,
            message: format!("failed to read blob {hash}: {e}"),
        })
    }

    fn temp_path(&self) -> PathBuf {
        let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        self.root.join(format!(".tmp-{pid}-{seq}"))
    }

    fn finalize_blob(&self, tmp: &Path, dest: &Path) -> Result<(), Error> {
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|e| Error::Engine {
                path: None,
                message: format!("failed to create blob shard `{}`: {e}", parent.display()),
            })?;
        }

        let mut perms = fs::metadata(tmp)
            .map_err(|e| Error::Engine {
                path: None,
                message: format!("failed to stat temp blob `{}`: {e}", tmp.display()),
            })?
            .permissions();
        perms.set_readonly(true);
        fs::set_permissions(tmp, perms).map_err(|e| Error::Engine {
            path: None,
            message: format!("failed to mark blob `{}` read-only: {e}", tmp.display()),
        })?;

        if dest.exists() {
            let _ = fs::remove_file(tmp);
            return Ok(());
        }

        fs::rename(tmp, dest).map_err(|e| {
            let _ = fs::remove_file(tmp);
            Error::Engine {
                path: None,
                message: format!("failed to commit blob `{}`: {e}", dest.display()),
            }
        })
    }
}

fn hash_file_full(path: &Path) -> Result<BlobHash, Error> {
    let mut file = File::open(path).map_err(|e| Error::Engine {
        path: None,
        message: format!("failed to open `{}` for hashing: {e}", path.display()),
    })?;
    let mut hasher = Xxh3::new();
    let mut buf = [0u8; STREAM_BUF_BYTES];
    loop {
        let n = file.read(&mut buf).map_err(|e| Error::Engine {
            path: None,
            message: format!("failed to read `{}` for hashing: {e}", path.display()),
        })?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(BlobHash::from_bytes(hasher.digest128().to_le_bytes()))
}

#[cfg(test)]
mod tests {
    use super::BlobStore;
    use tempfile::TempDir;

    #[test]
    fn puts_and_gets_immutable_bytes_with_deduplication() {
        let dir = TempDir::new().unwrap_or_else(|e| panic!("tempdir: {e}"));
        let store = BlobStore::new(dir.path()).unwrap_or_else(|e| panic!("blob store: {e}"));

        let h1 = store
            .put_bytes(b"hello blob")
            .unwrap_or_else(|e| panic!("put 1: {e}"));
        let h2 = store
            .put_bytes(b"hello blob")
            .unwrap_or_else(|e| panic!("put 2: {e}"));
        assert_eq!(h1, h2);
        assert!(store.exists(&h1));
        assert_eq!(store.get(&h1), Ok(b"hello blob".to_vec()));

        let meta =
            std::fs::metadata(store.blob_path(&h1)).unwrap_or_else(|e| panic!("blob meta: {e}"));
        assert!(meta.permissions().readonly());
    }

    #[test]
    fn puts_file_via_reflink_or_copy_and_reads_back() {
        let dir = TempDir::new().unwrap_or_else(|e| panic!("tempdir: {e}"));
        let src_dir = TempDir::new().unwrap_or_else(|e| panic!("src_dir: {e}"));
        let src_file = src_dir.path().join("sample.bin");
        std::fs::write(&src_file, b"copy-on-write content")
            .unwrap_or_else(|e| panic!("write src: {e}"));

        let store = BlobStore::new(dir.path()).unwrap_or_else(|e| panic!("blob store: {e}"));
        let hash = store
            .put_file(&src_file)
            .unwrap_or_else(|e| panic!("put_file: {e}"));

        assert_eq!(store.get(&hash), Ok(b"copy-on-write content".to_vec()));
        assert_eq!(
            store
                .put_bytes(b"copy-on-write content")
                .unwrap_or_else(|e| panic!("put_bytes: {e}")),
            hash
        );
    }
}
