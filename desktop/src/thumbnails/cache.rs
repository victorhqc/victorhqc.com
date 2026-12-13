use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};
use tempfile::NamedTempFile;

#[derive(Clone)]
pub(super) struct Cache {
    directory: PathBuf,
    limit: u64,
}

impl Cache {
    pub(super) fn configured() -> Option<Self> {
        Some(Self {
            directory: env::home_dir()?.join("Library/Caches/com.victorhqc.desktop/previews-v1"),
            limit: 128 * 1024 * 1024,
        })
    }

    pub(super) fn path(&self, request: &super::ThumbnailRequest) -> PathBuf {
        let key = Sha256::new()
            .chain_update(&request.storage.endpoint)
            .chain_update([0])
            .chain_update(&request.storage.bucket)
            .chain_update([0])
            .chain_update(&request.photo.id)
            .chain_update([0])
            .chain_update(request.digest.as_deref().unwrap_or(b"legacy"))
            .finalize();

        self.directory.join(format!("{key:x}.jpg"))
    }

    pub(super) fn read(&self, path: &Path) -> Option<Vec<u8>> {
        let mut file = fs::File::open(path).ok()?;
        let metadata = file.metadata().ok()?;

        if !metadata.is_file() || metadata.len() > self.limit {
            return None;
        }

        let mut bytes = Vec::with_capacity(metadata.len() as usize);
        file.read_to_end(&mut bytes).ok()?;
        let _ = file.set_modified(SystemTime::now());

        Some(bytes)
    }

    pub(super) fn store(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        if bytes.len() as u64 > self.limit {
            return Ok(());
        }

        fs::create_dir_all(&self.directory)?;

        let directory = fs::File::open(&self.directory)?;
        directory.lock()?;

        let mut file = NamedTempFile::new_in(&self.directory)?;
        file.write_all(bytes)?;
        file.persist(path)?;

        self.evict()
    }

    fn evict(&self) -> io::Result<()> {
        let mut total = 0;
        let mut entries = Vec::new();

        for entry in fs::read_dir(&self.directory)? {
            let entry = entry?;
            let path = entry.path();
            let owned = path
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.strip_suffix(".jpg"))
                .is_some_and(|key| key.len() == 64 && key.bytes().all(|c| c.is_ascii_hexdigit()));

            if !owned || !entry.file_type()?.is_file() {
                continue;
            }

            let meta = entry.metadata()?;
            total += meta.len();

            entries.push((meta.modified()?, meta.len(), path));
        }

        if total <= self.limit {
            return Ok(());
        }

        entries.sort_unstable_by_key(|entry| entry.0);

        for (_, size, path) in entries {
            if fs::remove_file(path).is_ok() {
                total -= size;
            }
            if total <= self.limit {
                break;
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bound_the_cache() {
        let home = tempfile::tempdir().unwrap();
        let cache = Cache {
            directory: home.path().join("previews"),
            limit: 8,
        };
        fs::create_dir(&cache.directory).unwrap();
        let original = cache.directory.join("original.jpg");
        let catalog = home.path().join("catalog.db");
        fs::write(&original, b"original").unwrap();
        fs::write(&catalog, b"catalog").unwrap();
        let a = cache.directory.join(format!("{:064x}.jpg", 1));
        let b = cache.directory.join(format!("{:064x}.jpg", 2));
        let c = cache.directory.join(format!("{:064x}.jpg", 3));
        cache.store(&a, b"aaa").unwrap();
        cache.store(&b, b"bbb").unwrap();
        for path in [&a, &b] {
            fs::File::open(path)
                .unwrap()
                .set_modified(SystemTime::UNIX_EPOCH)
                .unwrap();
        }
        assert_eq!(cache.read(&b).unwrap(), b"bbb");
        cache.store(&c, b"ccccc").unwrap();
        assert_eq!(fs::read(&original).unwrap(), b"original");
        assert!(!a.exists(), "oldest preview must become a cache miss");
        assert_eq!(fs::read(&b).unwrap(), b"bbb");
        assert_eq!(fs::read(&c).unwrap(), b"ccccc");
        cache.store(&a, b"oversized").unwrap();
        assert!(!a.exists());
        assert_eq!(fs::read(catalog).unwrap(), b"catalog");
    }
}
