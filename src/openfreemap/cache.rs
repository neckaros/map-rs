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

/// The length of a file name's hash, in hex digits (128 bits).
const HASH_DIGITS: usize = 32;

/// A folder of downloaded tiles: at most `max_bytes` of them, the least recently used
/// removed first when a new one would pass the cap.
///
/// Keys are the tiles' URLs. OpenFreeMap's URLs name the version of the planet they
/// come from, so a tile kept never goes out of date: a new version has new URLs, and
/// the tiles of the old one go as the least recently used. A tile's file is named by
/// a 128-bit hash of its key, in lowercase hex: short, the same on every system and
/// in every version.
///
/// The folder is the cache's: a `.mvt` file there not named so is removed at
/// opening.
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
    /// there are counted (the oldest removed if they pass the cap); files left half
    /// written, and tiles not named as this version names them, are removed.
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
            if !is_file_name(&name.to_string_lossy()) {
                // Named another way, as before 0.2: never asked for again.
                let _ = fs::remove_file(&path);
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

/// The file kept for `key`: a 128-bit FNV-1a hash of it in lowercase hex, the same in
/// every run and every Rust version, then the extension.
fn file_name(key: &str) -> String {
    format!("{}.{EXTENSION}", key_hash(key))
}

/// A 128-bit FNV-1a hash of `key` in lowercase hex, 32 digits: the same in every run
/// and every Rust version.
pub(crate) fn key_hash(key: &str) -> String {
    const OFFSET: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    const PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;
    let hash = key.bytes().fold(OFFSET, |hash, byte| {
        (hash ^ u128::from(byte)).wrapping_mul(PRIME)
    });
    format!("{hash:032x}")
}

/// Whether `name` is the name of a file kept, as [`file_name`] makes them.
fn is_file_name(name: &str) -> bool {
    name.strip_suffix(EXTENSION)
        .and_then(|stem| stem.strip_suffix('.'))
        .is_some_and(|hash| {
            hash.len() == HASH_DIGITS
                && hash
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::openfreemap::testing::TempDir;

    #[test]
    fn keys_become_short_lowercase_hashes() {
        // The same in every run and every version: a cache kept is found again.
        assert_eq!(file_name(""), "6c62272e07bb014262b821756295c58d.mvt");
        let url = "https://tiles.openfreemap.org/planet/20261214_190122_pt/14/8299/5636.pbf";
        let name = file_name(url);
        assert_eq!(name, "0a36c348bf8324f29d91f64efe469d22.mvt");
        // FNV-1a's own test value.
        assert_eq!(file_name("a"), "d228cb696f1a8caf78912b704e4a8964.mvt");
        assert!(is_file_name(&name));
        assert_eq!(name, name.to_ascii_lowercase());
        // Keys differing only by case or by a byte get files of their own.
        assert_ne!(file_name("a/B"), file_name("a/b"));
        assert_ne!(file_name("a/b_c"), file_name("a_b/c"));
        assert_eq!(file_name(&"x".repeat(4000)).len(), HASH_DIGITS + 4);
        assert_ne!(file_name(&"x".repeat(400)), file_name(&"x".repeat(401)));
        // Reserved names on some systems never come out.
        assert!(is_file_name(&file_name("CON")));
        assert!(!is_file_name("CON.mvt"));
        assert!(!is_file_name("6C62272E07BB014262B821756295C58D.mvt"));
        assert!(!is_file_name("6c62272e07bb014262b821756295c58d.part"));
    }

    #[test]
    fn files_named_another_way_are_removed_never_counted() {
        let dir = TempDir::new("old-names");
        fs::create_dir_all(&dir.0).unwrap();
        // A tile named as the drafts of 0.2 did, and a file that is not a tile.
        fs::write(
            dir.0.join("https_3A_2F_2Ftiles.example_2F1.pbf.mvt"),
            [0; 100],
        )
        .unwrap();
        fs::write(dir.0.join("notes.txt"), b"mine").unwrap();
        let cache = DiskCache::open(&dir.0, 1000).unwrap();
        assert_eq!(cache.size(), 0);
        assert!(
            !dir.0
                .join("https_3A_2F_2Ftiles.example_2F1.pbf.mvt")
                .exists()
        );
        assert!(dir.0.join("notes.txt").exists());
        cache.put("https://tiles.example/1.pbf", &[1; 10]);
        drop(cache);
        let cache = DiskCache::open(&dir.0, 1000).unwrap();
        assert_eq!(cache.size(), 10);
        assert_eq!(cache.get("https://tiles.example/1.pbf"), Some(vec![1; 10]));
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
