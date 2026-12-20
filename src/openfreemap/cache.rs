//! A folder of downloaded tiles, capped in size, the least recently used removed first.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

/// The extension of the files the cache keeps.
const EXTENSION: &str = "mvt";

/// The extension of a file being written, renamed when whole.
const PARTIAL: &str = "part";

/// File names longer than this end with a hash of the key instead.
const MAX_NAME: usize = 160;

/// A folder of downloaded tiles: at most `max_bytes` of them, the least recently used
/// removed first when a new one would pass the cap.
///
/// Keys are the tiles' URLs. OpenFreeMap's URLs name the version of the planet they
/// come from, so a tile kept never goes out of date: a new version has new URLs, and
/// the tiles of the old one go as the least recently used.
///
/// It is shared between the threads drawing tiles: a file is published, read and
/// removed under the lock of the index, so the index always says what the folder
/// holds (a file is written beside it first, outside the lock). The order of use is
/// kept across runs in the files' modification times. One process uses a folder at a
/// time.
///
/// A file that cannot be written or read is a tile not kept, never an error: the tile
/// is downloaded again.
#[derive(Debug)]
pub struct DiskCache {
    dir: PathBuf,
    max_bytes: u64,
    index: Mutex<Index>,
    /// Numbers the files being written, so two threads never write the same one.
    writes: AtomicU64,
}

/// The files kept: their size and when each was last used.
#[derive(Debug, Default)]
struct Index {
    /// File name to its size and the tick it was last used at.
    files: HashMap<String, (u64, u64)>,
    /// Tick to file name: the least recently used first.
    order: BTreeMap<u64, String>,
    total: u64,
    tick: u64,
}

impl Index {
    /// Marks `name` used now.
    fn touch(&mut self, name: &str) -> bool {
        let Some((_, used)) = self.files.get_mut(name) else {
            return false;
        };
        self.order.remove(used);
        self.tick += 1;
        *used = self.tick;
        self.order.insert(self.tick, name.to_owned());
        true
    }

    fn insert(&mut self, name: String, size: u64) {
        self.remove(&name);
        self.tick += 1;
        self.total += size;
        self.order.insert(self.tick, name.clone());
        self.files.insert(name, (size, self.tick));
    }

    fn remove(&mut self, name: &str) -> bool {
        let Some((size, used)) = self.files.remove(name) else {
            return false;
        };
        self.order.remove(&used);
        self.total -= size;
        true
    }

    /// Takes the least recently used files out while past `max`: their names.
    fn evict(&mut self, max: u64) -> Vec<String> {
        let mut gone = Vec::new();
        while self.total > max {
            let Some((_, name)) = self.order.pop_first() else {
                break;
            };
            if let Some((size, _)) = self.files.remove(&name) {
                self.total -= size;
            }
            gone.push(name);
        }
        gone
    }
}

impl DiskCache {
    /// The cache in `dir`, made if missing, holding at most `max_bytes`: the files
    /// there are counted (the oldest removed if they pass the cap) and files left
    /// half written are removed.
    pub fn open(dir: impl Into<PathBuf>, max_bytes: u64) -> io::Result<DiskCache> {
        let dir = dir.into();
        fs::create_dir_all(&dir)?;
        let mut found = Vec::new();
        for entry in fs::read_dir(&dir)? {
            let Ok(entry) = entry else { continue };
            let path = entry.path();
            let extension = path.extension().and_then(|e| e.to_str());
            if extension == Some(PARTIAL) {
                let _ = fs::remove_file(&path);
                continue;
            }
            if extension != Some(EXTENSION) {
                continue;
            }
            let (Ok(metadata), Some(name)) = (entry.metadata(), path.file_name()) else {
                continue;
            };
            if !metadata.is_file() {
                continue;
            }
            let used = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            found.push((used, name.to_string_lossy().into_owned(), metadata.len()));
        }
        found.sort();
        let mut index = Index::default();
        for (_, name, size) in found {
            index.insert(name, size);
        }
        let cache = DiskCache {
            dir,
            max_bytes,
            index: Mutex::new(Index::default()),
            writes: AtomicU64::new(0),
        };
        let gone = index.evict(max_bytes);
        cache.delete(gone);
        *cache.lock() = index;
        Ok(cache)
    }

    /// Its folder.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The most it holds, in bytes.
    pub fn max_bytes(&self) -> u64 {
        self.max_bytes
    }

    /// What it holds now, in bytes.
    pub fn size(&self) -> u64 {
        self.lock().total
    }

    /// The bytes kept for `key`, marked used now; `None` when none are.
    pub fn get(&self, key: &str) -> Option<Vec<u8>> {
        let name = file_name(key);
        let mut index = self.lock();
        if !index.touch(&name) {
            return None;
        }
        let path = self.dir.join(&name);
        match fs::read(&path) {
            Ok(bytes) => {
                // The order of use, kept for the next run.
                if let Ok(file) = fs::File::options().write(true).open(&path) {
                    let _ = file.set_modified(SystemTime::now());
                }
                Some(bytes)
            }
            Err(_) => {
                index.remove(&name);
                None
            }
        }
    }

    /// Keeps `bytes` for `key`, removing the least recently used files past the cap.
    /// Bytes larger than the cap are not kept.
    pub fn put(&self, key: &str, bytes: &[u8]) {
        let size = bytes.len() as u64;
        if size > self.max_bytes {
            return;
        }
        let name = file_name(key);
        let number = self.writes.fetch_add(1, Ordering::Relaxed);
        let partial = self.dir.join(format!("{name}.{number}.{PARTIAL}"));
        if fs::write(&partial, bytes).is_err() {
            let _ = fs::remove_file(&partial);
            return;
        }
        // Published, counted and the files past the cap removed in one go: two writes
        // of the same key, or a write and an eviction, never cross.
        let mut index = self.lock();
        if fs::rename(&partial, self.dir.join(&name)).is_err() {
            let _ = fs::remove_file(&partial);
            return;
        }
        index.insert(name, size);
        let gone = index.evict(self.max_bytes);
        self.delete(gone);
    }

    /// Removes what is kept for `key`.
    pub fn remove(&self, key: &str) {
        let name = file_name(key);
        let mut index = self.lock();
        if index.remove(&name) {
            let _ = fs::remove_file(self.dir.join(name));
        }
    }

    /// Reads a small file of the folder the cap does not count, never removed: what a
    /// source keeps across runs besides its tiles.
    pub(crate) fn read_pinned(&self, name: &str) -> Option<Vec<u8>> {
        fs::read(self.dir.join(name)).ok()
    }

    /// Writes a file read by [`DiskCache::read_pinned`].
    pub(crate) fn write_pinned(&self, name: &str, bytes: &[u8]) {
        let number = self.writes.fetch_add(1, Ordering::Relaxed);
        let partial = self.dir.join(format!("{name}.{number}.{PARTIAL}"));
        if fs::write(&partial, bytes).is_err() || fs::rename(&partial, self.dir.join(name)).is_err()
        {
            let _ = fs::remove_file(&partial);
        }
    }

    fn delete(&self, names: Vec<String>) {
        for name in names {
            let _ = fs::remove_file(self.dir.join(name));
        }
    }

    fn lock(&self) -> MutexGuard<'_, Index> {
        self.index.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The file kept for `key`: its letters, digits, dots and dashes as they are, every
/// other byte as `_` and two hex digits, so two keys never share a file. A long key
/// is cut, a hash of it at the end.
fn file_name(key: &str) -> String {
    let mut name = String::with_capacity(key.len() + 8);
    for byte in key.bytes() {
        if byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'.' {
            name.push(char::from(byte));
        } else {
            name.push_str(&format!("_{byte:02X}"));
        }
    }
    if name.len() > MAX_NAME {
        // FNV-1a: the same in every run and every Rust version.
        let hash = key.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
        name.truncate(MAX_NAME - 17);
        name.push_str(&format!("-{hash:016x}"));
    }
    name.push('.');
    name.push_str(EXTENSION);
    name
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::openfreemap::testing::TempDir;

    #[test]
    fn keys_become_distinct_file_names() {
        assert_eq!(file_name("a/b_c"), "a_2Fb_5Fc.mvt");
        assert_ne!(file_name("a/b_c"), file_name("a_b/c"));
        let url = "https://tiles.openfreemap.org/planet/20261214_190122_pt/14/8299/5636.pbf";
        assert_eq!(
            file_name(url),
            "https_3A_2F_2Ftiles.openfreemap.org_2Fplanet_2F20261214_5F190122_5Fpt_2F14_2F8299_2F5636.pbf.mvt"
        );
        let long = "x".repeat(400);
        let name = file_name(&long);
        assert!(name.len() <= MAX_NAME + 4);
        assert_ne!(name, file_name(&"x".repeat(401)));
    }

    #[test]
    fn the_least_recently_used_tiles_go_past_the_cap() {
        let dir = TempDir::new("lru");
        let cache = DiskCache::open(&dir.0, 300).unwrap();
        cache.put("a", &[1; 100]);
        cache.put("b", &[2; 100]);
        cache.put("c", &[3; 100]);
        assert_eq!(cache.size(), 300);
        // `a` used: `b` is now the least recently used.
        assert_eq!(cache.get("a"), Some(vec![1; 100]));
        cache.put("d", &[4; 100]);
        assert_eq!(cache.size(), 300);
        assert_eq!(cache.get("b"), None);
        assert!(!dir.0.join(file_name("b")).exists());
        for key in ["a", "c", "d"] {
            assert!(cache.get(key).is_some(), "{key}");
        }
        // Replacing a tile counts it once.
        cache.put("d", &[5; 50]);
        assert_eq!(cache.size(), 250);
        assert_eq!(cache.get("d"), Some(vec![5; 50]));
        // Too large for the cap: not kept, nothing removed.
        cache.put("huge", &[0; 301]);
        assert_eq!(cache.get("huge"), None);
        assert_eq!(cache.size(), 250);
        // One tile taking most of the cap pushes the others out.
        cache.put("big", &[6; 280]);
        assert_eq!(cache.size(), 280);
        assert_eq!(cache.get("big").map(|b| b.len()), Some(280));
        cache.remove("big");
        assert_eq!(cache.size(), 0);
        assert_eq!(cache.get("big"), None);
    }

    #[test]
    fn the_order_of_use_and_the_cap_hold_across_runs() {
        let dir = TempDir::new("reopen");
        {
            let cache = DiskCache::open(&dir.0, 1000).unwrap();
            for key in ["old", "mid", "new"] {
                cache.put(key, &[0; 100]);
                // Modification times are coarse on some systems.
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            assert!(cache.get("old").is_some());
            cache.write_pinned("state.json", b"{}");
        }
        // A file half written by a run that stopped is removed.
        fs::write(dir.0.join("x.mvt.3.part"), b"half").unwrap();
        // Reopened with a smaller cap: the least recently used go first (`mid`).
        let cache = DiskCache::open(&dir.0, 250).unwrap();
        assert_eq!(cache.size(), 200);
        assert_eq!(cache.get("mid"), None);
        assert!(cache.get("old").is_some());
        assert!(cache.get("new").is_some());
        assert!(!dir.0.join("x.mvt.3.part").exists());
        // A pinned file is not counted, and stays.
        assert_eq!(cache.read_pinned("state.json"), Some(b"{}".to_vec()));
        assert_eq!(cache.dir(), dir.0.as_path());
        assert_eq!(cache.max_bytes(), 250);
    }

    #[test]
    fn threads_share_the_cache() {
        let dir = TempDir::new("threads");
        let cache = DiskCache::open(&dir.0, 64 * 50).unwrap();
        std::thread::scope(|scope| {
            for thread in 0..8 {
                let cache = &cache;
                scope.spawn(move || {
                    for i in 0..40 {
                        let key = format!("{thread}/{i}");
                        cache.put(&key, &[thread; 64]);
                        if let Some(bytes) = cache.get(&key) {
                            assert_eq!(bytes, vec![thread; 64]);
                        }
                    }
                });
            }
        });
        assert!(cache.size() <= 64 * 50);
        let files = fs::read_dir(&dir.0).unwrap().count() as u64;
        assert_eq!(files * 64, cache.size());
    }

    #[test]
    fn writes_of_the_same_key_at_once_count_the_file_kept() {
        let dir = TempDir::new("same-key");
        let cache = DiskCache::open(&dir.0, 1 << 20).unwrap();
        std::thread::scope(|scope| {
            for thread in 1..=8u8 {
                let cache = &cache;
                scope.spawn(move || {
                    for round in 0..50 {
                        let bytes = vec![thread; usize::from(thread) * 10 + round];
                        cache.put("same", &bytes);
                        if let Some(read) = cache.get("same") {
                            // Whole: one write's bytes, never two mixed.
                            assert!(read.iter().all(|&b| b == read[0]));
                        }
                    }
                });
            }
        });
        // The size counted is the file kept.
        let kept = fs::metadata(dir.0.join(file_name("same"))).unwrap().len();
        assert_eq!(cache.size(), kept);
        assert_eq!(cache.get("same").map(|b| b.len() as u64), Some(kept));
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
    }
}
