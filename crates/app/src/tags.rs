//! Profile-local labels. Keep paths in their original spelling for navigation.
use arke_core::path::key;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Tags {
    pub(crate) colors: BTreeMap<String, u32>,
    items: BTreeMap<String, (PathBuf, BTreeSet<String>)>,
}

impl Tags {
    pub(crate) fn labels(&self, path: &Path) -> impl Iterator<Item = &String> {
        self.items
            .get(&key(path))
            .into_iter()
            .flat_map(|(_, tags)| tags)
    }

    pub(crate) fn matches(&self, path: &Path, needle: &str) -> bool {
        self.labels(path)
            .any(|tag| tag.to_lowercase().contains(needle))
    }

    pub(crate) fn results<'a>(&'a self, needle: &'a str) -> impl Iterator<Item = &'a PathBuf> {
        self.items
            .values()
            .filter(move |(path, labels)| {
                labels
                    .iter()
                    .any(|label| label.to_lowercase().contains(needle))
                    || path.to_string_lossy().to_lowercase().contains(needle)
            })
            .map(|(path, _)| path)
    }

    pub(crate) fn save(&mut self, old: Option<&str>, name: &str, color: u32) {
        let name = name.trim();
        if name.is_empty() || name.contains(char::is_control) {
            return;
        }
        if let Some(old) = old
            && old != name
        {
            if self.colors.contains_key(name) || self.colors.remove(old).is_none() {
                return;
            }
            for (_, labels) in self.items.values_mut() {
                if labels.remove(old) {
                    labels.insert(name.to_owned());
                }
            }
        }
        self.colors.insert(name.to_owned(), color);
    }

    pub(crate) fn remove(&mut self, name: &str) {
        self.colors.remove(name);
        self.items.retain(|_, (_, tags)| {
            tags.remove(name);
            !tags.is_empty()
        });
    }

    pub(crate) fn toggle(&mut self, paths: &[PathBuf], name: &str) {
        if !self.colors.contains_key(name) {
            return;
        }
        let remove = paths.iter().all(|p| self.labels(p).any(|s| s == name));
        for path in paths {
            let id = key(path);
            if remove {
                if let Some((_, tags)) = self.items.get_mut(&id) {
                    tags.remove(name);
                    if tags.is_empty() {
                        self.items.remove(&id);
                    }
                }
            } else {
                self.items
                    .entry(id)
                    .or_insert_with(|| (path.clone(), BTreeSet::new()))
                    .1
                    .insert(name.to_owned());
            }
        }
    }

    pub(crate) fn rebase(&mut self, changes: &crate::workspace::Renames) {
        let mut moved = Vec::new();
        self.items.retain(|_, (path, tags)| {
            if let Some(to) = changes.rebased(path) {
                moved.push((to, std::mem::take(tags)));
                false
            } else {
                true
            }
        });
        for (path, tags) in moved {
            self.items.insert(key(&path), (path, tags));
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::{settings::Settings, workspace::Renames};

    #[test]
    fn tags_survive_reload_and_a_move_to_a_share() {
        let mut settings = Settings::default();
        let dir = PathBuf::from(r"C:\Studio");
        let dest = PathBuf::from(r"\\nas\Team");
        let image = dir.join("Render.psd");
        settings.tags.save(None, "Review", 0xff0000);
        settings.tags.save(None, "Макет", 0x112233);
        settings
            .tags
            .toggle(&[dir.clone(), image.clone()], "Review");
        settings.tags.toggle(&[image], "Макет");
        let mut loaded: Settings =
            serde_json::from_slice(&serde_json::to_vec(&settings).unwrap()).unwrap();
        loaded.follow_renames(&Renames::new([(dir.as_path(), dest.as_path())]));
        let tags = &mut loaded.tags;
        tags.save(Some("Review"), "Ready", 0x008800);
        assert_eq!(tags.results("ready").count(), 2);
        assert_eq!(tags.colors["Ready"], 0x008800);
        assert!(!tags.matches(&dir, ""));
        assert!(tags.matches(&dest.join("render.PSD"), "мак"));
        tags.remove("Ready");
        assert_eq!(tags.results("").count(), 1);
        tags.toggle(&[dest.join("Render.psd")], "Макет");
        assert_eq!(tags.results("").count(), 0);
    }
}
