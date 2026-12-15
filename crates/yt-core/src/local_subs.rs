//! Channels subscribed to without an account, kept on this device in `local_subscriptions.json`
//! (#68). Signed out, YouTube refuses `subscription/subscribe`, so Subscribe saves the channel
//! here instead, as SmartTube does (MediaServiceCore's `ActionsServiceWrapper` and its
//! Subscriptions channel group). The Subscriptions section then shows these channels' newest
//! videos from their RSS feeds, and Channels lists them, ahead of the channel groups' channels.
//!
//! The list is cached in memory after the first read (the player asks while drawing); every
//! change goes through this module, which saves the file at once.

use crate::channel_groups::ChannelRef;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const FILE_NAME: &str = "local_subscriptions.json";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LocalSubs {
    /// Newest first.
    #[serde(default)]
    pub channels: Vec<ChannelRef>,
    #[serde(skip)]
    path: Option<PathBuf>,
}

impl LocalSubs {
    pub fn load() -> Self {
        Self::load_from(&crate::paths::data_file(FILE_NAME))
    }

    pub fn load_from(path: &Path) -> Self {
        let mut s: LocalSubs = crate::fsutil::load_json_or_default(path);
        // A hand-edited or damaged file: no blank ids, no duplicates.
        let mut seen = std::collections::HashSet::new();
        s.channels.retain(|c| !c.id.trim().is_empty() && seen.insert(c.id.clone()));
        s.path = Some(path.to_path_buf());
        s
    }

    pub fn save(&self) -> Result<()> {
        let path = self.path.clone().unwrap_or_else(|| crate::paths::data_file(FILE_NAME));
        crate::fsutil::save_json(&path, self)
    }

    pub fn contains(&self, channel_id: &str) -> bool {
        self.channels.iter().any(|c| c.id == channel_id)
    }

    /// Adds the channel at the top, or fills in its missing name and picture. Returns true if
    /// the list changed.
    pub fn add(&mut self, c: ChannelRef) -> bool {
        if c.id.trim().is_empty() {
            return false;
        }
        if let Some(e) = self.channels.iter_mut().find(|e| e.id == c.id) {
            let mut changed = false;
            if !c.title.is_empty() && e.title != c.title {
                e.title = c.title;
                changed = true;
            }
            if c.icon.is_some() && e.icon != c.icon {
                e.icon = c.icon;
                changed = true;
            }
            return changed;
        }
        self.channels.insert(0, c);
        true
    }

    /// Returns true if the channel was in the list.
    pub fn remove(&mut self, channel_id: &str) -> bool {
        let n = self.channels.len();
        self.channels.retain(|c| c.id != channel_id);
        n != self.channels.len()
    }
}

static CACHE: Mutex<Option<LocalSubs>> = Mutex::new(None);

fn with_cache<T>(f: impl FnOnce(&mut LocalSubs) -> T) -> T {
    let mut g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(LocalSubs::load))
}

/// Whether the channel is in the list.
pub fn contains(channel_id: &str) -> bool {
    !channel_id.is_empty() && with_cache(|s| s.contains(channel_id))
}

/// Whether the list has no channel.
pub fn is_empty() -> bool {
    with_cache(|s| s.channels.is_empty())
}

/// The channels of the list, newest first.
pub fn channels() -> Vec<ChannelRef> {
    with_cache(|s| s.channels.clone())
}

/// Adds the channel (`on`) or removes it, and saves when that changed the list. Returns whether
/// it did.
pub fn set(c: ChannelRef, on: bool) -> Result<bool> {
    with_cache(|s| {
        let changed = if on { s.add(c) } else { s.remove(&c.id) };
        if changed {
            s.save()?;
        }
        Ok(changed)
    })
}

/// Drops the in-memory copy, so the next use reads the file again (after a restore).
pub fn reload() {
    *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(id: &str, title: &str) -> ChannelRef {
        ChannelRef { id: id.into(), title: title.into(), icon: None }
    }

    #[test]
    fn add_remove_contains() {
        let mut s = LocalSubs::default();
        assert!(s.add(ch("UC1", "One")));
        assert!(!s.add(ch("UC1", "One")), "already there");
        assert!(!s.add(ch("UC1", "")), "no name keeps the old one");
        assert!(s.add(ch("UC2", "Two")));
        assert!(!s.add(ch(" ", "Blank")));
        assert_eq!(s.channels.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["UC2", "UC1"], "newest first");
        assert!(s.add(ChannelRef { icon: Some("pic".into()), ..ch("UC1", "") }));
        assert_eq!(s.channels[1].title, "One");
        assert!(s.remove("UC1"));
        assert!(!s.remove("UC1"));
        assert!(!s.contains("UC1") && s.contains("UC2"));
    }

    #[test]
    fn roundtrip_and_damaged_file() {
        let dir = std::env::temp_dir().join(format!("ytn-localsubs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(FILE_NAME);
        let mut s = LocalSubs::load_from(&path);
        assert!(s.channels.is_empty());
        s.add(ch("UC1", "One"));
        s.save().unwrap();
        assert!(LocalSubs::load_from(&path).contains("UC1"));
        std::fs::write(&path, r#"{"channels":[{"id":"UC1"},{"id":""},{"id":"UC1","title":"x"},{"id":"UC2"}]}"#).unwrap();
        assert_eq!(LocalSubs::load_from(&path).channels.len(), 2);
        std::fs::write(&path, "not json").unwrap();
        assert!(LocalSubs::load_from(&path).channels.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
