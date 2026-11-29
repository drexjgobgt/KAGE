//! Persistent per-clip favourites and tags stored locally as JSON.
//! Kept in `%APPDATA%\KAGE\clip_meta.json`, keyed by absolute clip path.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::media::library::ClipMetadata;

/// User metadata for one clip. Both fields are `#[serde(default)]` so older
/// sidecar files (or entries written before a field existed) stay readable.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ClipMetaEntry {
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct StoreFile {
    #[serde(default)]
    entries: HashMap<String, ClipMetaEntry>,
}

const MAX_TAGS: usize = 12;
const MAX_TAG_LEN: usize = 24;

/// Shared tag cleaning used by both the single- and batch-tag paths: trim,
/// drop empties, cap length, dedupe, cap count.
fn clean_tags(tags: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    tags.into_iter()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .map(|t| t.chars().take(MAX_TAG_LEN).collect::<String>())
        .filter(|t| seen.insert(t.clone()))
        .take(MAX_TAGS)
        .collect()
}

pub struct ClipMetaStore {
    path: PathBuf,
    entries: HashMap<String, ClipMetaEntry>,
}

impl ClipMetaStore {
    pub fn load() -> Self {
        let path = store_path();
        let entries = std::fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<StoreFile>(&raw).ok())
            .map(|f| f.entries)
            .unwrap_or_default();
        Self { path, entries }
    }

    fn save(&self) -> Result<(), String> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let json = serde_json::to_string_pretty(&StoreFile {
            entries: self.entries.clone(),
        })
        .map_err(|e| e.to_string())?;
        let tmp = self
            .path
            .with_extension(format!("json.tmp.{}", std::process::id()));
        std::fs::write(&tmp, json).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            e.to_string()
        })?;
        std::fs::rename(&tmp, &self.path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            e.to_string()
        })
    }

    pub fn get(&self, path: &str) -> ClipMetaEntry {
        self.entries.get(path).cloned().unwrap_or_default()
    }

    /// Marks a clip as favourite (or unmarks it). Persists immediately.
    pub fn set_favorite(&mut self, path: &str, favorite: bool) -> Result<ClipMetaEntry, String> {
        {
            let entry = self.entries.entry(path.to_string()).or_default();
            entry.favorite = favorite;
        }
        self.save()?;
        Ok(self.entries.get(path).cloned().unwrap_or_default())
    }

    /// Replaces the tag set of a clip. Tags are trimmed, deduplicated,
    /// length-capped and limited in count, then persisted immediately.
    pub fn set_tags(&mut self, path: &str, tags: Vec<String>) -> Result<ClipMetaEntry, String> {
        let cleaned = clean_tags(tags);
        {
            let entry = self.entries.entry(path.to_string()).or_default();
            entry.tags = cleaned;
        }
        self.save()?;
        Ok(self.entries.get(path).cloned().unwrap_or_default())
    }

    /// Stars / unstars many clips with a single persist. Returns how many
    /// entries actually changed value (batch library management).
    pub fn set_favorite_many(&mut self, paths: &[String], favorite: bool) -> u32 {
        let mut changed = 0u32;
        for p in paths {
            let entry = self.entries.entry(p.clone()).or_default();
            if entry.favorite != favorite {
                entry.favorite = favorite;
                changed += 1;
            }
        }
        let _ = self.save();
        changed
    }

    /// Appends one tag to many clips (dedup + caps, single persist). Returns
    /// how many clips actually gained the tag.
    pub fn add_tag_many(&mut self, paths: &[String], tag: &str) -> u32 {
        let cleaned = clean_tags(vec![tag.to_string()]);
        let Some(tag) = cleaned.into_iter().next() else {
            return 0;
        };
        let mut changed = 0u32;
        for p in paths {
            let entry = self.entries.entry(p.clone()).or_default();
            if entry.tags.len() >= MAX_TAGS || entry.tags.contains(&tag) {
                continue;
            }
            entry.tags.push(tag.clone());
            changed += 1;
        }
        let _ = self.save();
        changed
    }

    /// Removes one tag from many clips (single persist). Returns how many
    /// clips actually lost the tag.
    pub fn remove_tag_many(&mut self, paths: &[String], tag: &str) -> u32 {
        let mut changed = 0u32;
        for p in paths {
            if let Some(entry) = self.entries.get_mut(p) {
                let before = entry.tags.len();
                entry.tags.retain(|t| t != tag);
                if entry.tags.len() != before {
                    changed += 1;
                }
            }
        }
        let _ = self.save();
        changed
    }

    /// Moves an entry to a new key (used when a clip is renamed on disk) so
    /// favourites and tags survive renames.
    pub fn migrate(&mut self, old_path: &str, new_path: &str) {
        if let Some(entry) = self.entries.remove(old_path) {
            self.entries.insert(new_path.to_string(), entry);
            let _ = self.save();
        }
    }

    /// Applies stored metadata onto a scanned clip list and prunes only entries
    /// whose path belongs to `root_dir` when that directory is currently online.
    /// Clips under other folders or temporarily disconnected drives stay intact.
    pub fn merge_into(&mut self, root_dir: &Path, clips: &mut [ClipMetadata]) {
        let live: std::collections::HashSet<String> =
            clips.iter().map(|c| c.path.clone()).collect();
        let dir_online = root_dir.is_dir();
        let before = self.entries.len();
        if dir_online {
            #[cfg(windows)]
            {
                let norm_root = root_dir
                    .to_string_lossy()
                    .replace('/', "\\")
                    .to_ascii_lowercase();
                let norm_prefix = if norm_root.ends_with('\\') {
                    norm_root
                } else {
                    format!("{norm_root}\\")
                };
                self.entries.retain(|path, _| {
                    if live.contains(path) {
                        return true;
                    }
                    let lower = path.replace('/', "\\").to_ascii_lowercase();
                    !lower.starts_with(&norm_prefix)
                });
            }
            #[cfg(not(windows))]
            {
                self.entries.retain(|path, _| {
                    if live.contains(path) {
                        return true;
                    }
                    !Path::new(path).starts_with(root_dir)
                });
            }
        }
        let dirty = self.entries.len() != before;
        for clip in clips.iter_mut() {
            if let Some(e) = self.entries.get(&clip.path) {
                clip.favorite = e.favorite;
                clip.tags = e.tags.clone();
            }
        }
        if dirty {
            let _ = self.save();
        }
    }
}

fn store_path() -> PathBuf {
    #[cfg(windows)]
    {
        if let Ok(appdata) = std::env::var("APPDATA") {
            return PathBuf::from(appdata).join("KAGE").join("clip_meta.json");
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("KAGE")
                .join("clip_meta.json");
        }
    }
    std::env::temp_dir().join("KAGE").join("clip_meta.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A store backed by a throwaway temp file (never touches the real
    /// `clip_meta.json`). Unique per test so parallel runs never collide.
    fn store(tag: &str) -> ClipMetaStore {
        let dir = std::env::temp_dir().join(format!(
            "kage-meta-{}-{tag}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        ClipMetaStore {
            path: dir.join("clip_meta.json"),
            entries: HashMap::new(),
        }
    }

    #[test]
    fn set_favorite_many_stars_all_and_counts_real_changes() {
        let mut s = store("fav");
        let paths = ["/a.mp4".to_string(), "/b.mp4".to_string()];
        assert_eq!(s.set_favorite_many(&paths, true), 2);
        assert!(s.get("/a.mp4").favorite);
        assert!(s.get("/b.mp4").favorite);
        // Re-applying the same value changes nothing.
        assert_eq!(s.set_favorite_many(&paths, true), 0);
        // Unstarring both counts as a change again.
        assert_eq!(s.set_favorite_many(&paths, false), 2);
        assert!(!s.get("/a.mp4").favorite);
        assert!(!s.get("/b.mp4").favorite);
    }

    #[test]
    fn set_favorite_many_with_empty_paths_is_a_noop() {
        let mut s = store("fav-empty");
        assert_eq!(s.set_favorite_many(&[], true), 0);
    }

    #[test]
    fn add_tag_many_appends_the_tag_to_each_clip_once() {
        let mut s = store("tag-add");
        let paths = ["/a.mp4".to_string(), "/b.mp4".to_string()];
        assert_eq!(s.add_tag_many(&paths, "clutch"), 2);
        assert_eq!(s.get("/a.mp4").tags, vec!["clutch"]);
        // Duplicate add changes nothing.
        assert_eq!(s.add_tag_many(&paths, "clutch"), 0);
        assert_eq!(s.get("/b.mp4").tags, vec!["clutch"]);
    }

    #[test]
    fn add_tag_many_cleans_the_tag() {
        let mut s = store("tag-clean");
        let p = ["/a.mp4".to_string()];
        // Trimmed, deduped, length-capped.
        assert_eq!(s.add_tag_many(&p, "  clutch  "), 1);
        assert_eq!(s.get("/a.mp4").tags, vec!["clutch"]);
        // Whitespace-only tags are rejected entirely.
        assert_eq!(s.add_tag_many(&p, "   "), 0);
        assert_eq!(s.get("/a.mp4").tags, vec!["clutch"]);
        // Over-long tags are truncated to MAX_TAG_LEN.
        assert_eq!(s.add_tag_many(&p, &"x".repeat(40)), 1);
        assert_eq!(s.get("/a.mp4").tags, vec!["clutch".to_string(), "x".repeat(24)]);
    }

    #[test]
    fn add_tag_many_stops_at_max_tags() {
        let mut s = store("tag-cap");
        let p = ["/a.mp4".to_string()];
        // Fill a clip to the cap with distinct tags.
        for i in 0..12 {
            assert_eq!(s.add_tag_many(&p, &format!("tag{i}")), 1);
        }
        assert_eq!(s.get("/a.mp4").tags.len(), 12);
        // A 13th distinct tag is silently ignored.
        assert_eq!(s.add_tag_many(&p, "overflow"), 0);
        assert_eq!(s.get("/a.mp4").tags.len(), 12);
    }

    #[test]
    fn remove_tag_many_removes_and_counts_affected_clips() {
        let mut s = store("tag-rm");
        let paths = ["/a.mp4".to_string(), "/b.mp4".to_string()];
        s.add_tag_many(&paths, "clutch");
        s.add_tag_many(&paths, "ace");
        // Removing a tag present on both counts both.
        assert_eq!(s.remove_tag_many(&paths, "clutch"), 2);
        assert_eq!(s.get("/a.mp4").tags, vec!["ace"]);
        assert_eq!(s.get("/b.mp4").tags, vec!["ace"]);
        // Removing a tag nobody has changes nothing.
        assert_eq!(s.remove_tag_many(&paths, "clutch"), 0);
        // A clip that never had the tag is not counted.
        let fresh = ["/c.mp4".to_string()];
        assert_eq!(s.remove_tag_many(&fresh, "ace"), 0);
    }

    #[test]
    fn batch_changes_persist_to_disk() {
        let mut s = store("persist");
        let paths = ["/a.mp4".to_string()];
        s.set_favorite_many(&paths, true);
        s.add_tag_many(&paths, "clutch");
        // The sidecar file was written on each batch call — read it back raw.
        let raw = std::fs::read_to_string(&s.path).unwrap();
        assert!(raw.contains("\"favorite\": true"), "raw: {raw}");
        assert!(raw.contains("clutch"), "raw: {raw}");
    }

    #[test]
    fn merge_into_preserves_posix_subfolder_and_external_entries() {
        let root = std::env::temp_dir().join(format!("kage-posix-{}", std::process::id()));
        let sub = root.join("valorant");
        std::fs::create_dir_all(&sub).unwrap();
        let clip_path = sub.join("KAGE_Replay_1.mp4").to_string_lossy().to_string();
        let external_path = "/tmp/other-folder/clip.mp4".to_string();
        let stale_in_root = root.join("deleted.mp4").to_string_lossy().to_string();

        let mut s = store("posix-merge");
        s.set_favorite_many(
            &[clip_path.clone(), external_path.clone(), stale_in_root.clone()],
            true,
        );
        s.add_tag_many(std::slice::from_ref(&clip_path), "clutch");

        let mut clips = vec![ClipMetadata {
            id: "1".into(),
            path: clip_path.clone(),
            file_name: "KAGE_Replay_1.mp4".into(),
            title: "KAGE_Replay_1".into(),
            duration_seconds: 15.0,
            size_bytes: 1024,
            created_unix_ms: 0,
            width: 1920,
            height: 1080,
            fps: 60,
            has_audio: true,
            game: Some("valorant".into()),
            thumbnail: None,
            favorite: false,
            tags: Vec::new(),
            external: false,
        }];

        s.merge_into(&root, &mut clips);

        assert!(clips[0].favorite, "live clip should receive favorite flag");
        assert_eq!(clips[0].tags, vec!["clutch"]);
        assert!(s.get(&clip_path).favorite, "live clip entry should survive");
        assert!(s.get(&external_path).favorite, "external clip entry should survive");
        assert!(!s.get(&stale_in_root).favorite, "stale clip inside root_dir should be pruned");

        let _ = std::fs::remove_dir_all(&root);
        if let Some(store_dir) = s.path.parent() {
            let _ = std::fs::remove_dir_all(store_dir);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_store_path_uses_application_support() {
        let home = std::env::var("HOME").expect("HOME set on macOS");
        let expected = PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("KAGE")
            .join("clip_meta.json");
        assert_eq!(super::store_path(), expected);
    }
}
