//! Read-only Git badges for a local folder. libgit2 runs off the UI thread;
//! no command line, credential prompts, index writes or network transport.
use super::Explorer;
use crate::{
    theme::{self, UiFont as _},
    workspace::TooltipBelowExt as _,
};
use git2::{Repository, Status, StatusOptions};
use gpui::{AnyElement, Context, Task, div, prelude::*};
use rust_i18n::t;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
enum Mark {
    Untracked,
    Added,
    Modified,
    Deleted,
    Conflict,
}

impl Mark {
    fn of(s: Status) -> Option<Self> {
        if s.is_ignored() || s.is_empty() {
            None
        } else if s.is_conflicted() {
            Some(Self::Conflict)
        } else if s.is_wt_deleted() || s.is_index_deleted() {
            Some(Self::Deleted)
        } else if s.is_index_new() {
            Some(Self::Added)
        } else if s.is_wt_new() {
            Some(Self::Untracked)
        } else {
            Some(Self::Modified)
        }
    }
}

type Marks = HashMap<String, Mark>;

fn local(path: &Path) -> bool {
    path.is_absolute()
        && !arke_core::site::off_disk(path)
        && !arke_core::path::is_unc(path)
        && !crate::platform::sys::is_network_path(path)
}

fn read(dir: &Path) -> Option<Marks> {
    if !local(dir)
        || dir.components().any(|c| {
            c.as_os_str()
                .eq_ignore_ascii_case(std::ffi::OsStr::new(".git"))
        })
    {
        return None;
    }
    let dir = std::fs::canonicalize(dir).ok()?;
    let dir = arke_core::path::unverbatim(&dir);
    if !local(&dir) {
        return None;
    }
    let root = dir.ancestors().find(|p| p.join(".git").exists())?;
    let marker = root.join(".git");
    let meta = marker.symlink_metadata().ok()?;
    if meta.file_type().is_symlink() {
        return None;
    }
    // Worktrees have a text file instead of a .git directory.
    if meta.is_file() {
        if meta.len() > 32768 {
            return None;
        }
        let link = std::fs::read_to_string(&marker).ok()?;
        let target = root.join(link.trim().strip_prefix("gitdir: ")?);
        if !local(&target) {
            return None;
        }
    }
    let repo = Repository::open(root).ok()?;
    let workdir = repo.workdir()?;
    if !local(workdir) || arke_core::path::key(workdir) != arke_core::path::key(root) {
        return None;
    }
    let prefix = dir.strip_prefix(root).ok()?.to_str()?.replace('\\', "/");
    let mut opts = StatusOptions::new();
    opts.include_untracked(true)
        .include_ignored(false)
        .recurse_untracked_dirs(false)
        .exclude_submodules(true)
        .update_index(false)
        .disable_pathspec_match(true);
    if !prefix.is_empty() {
        opts.pathspec(prefix.as_str());
    }
    let statuses = repo.statuses(Some(&mut opts)).ok()?;
    let mut marks = Marks::new();
    for entry in statuses.iter() {
        let (Ok(path), Some(mark)) = (entry.path(), Mark::of(entry.status())) else {
            continue;
        };
        let relative = if prefix.is_empty() {
            path
        } else {
            let Some(name) = path.strip_prefix(&prefix).and_then(|s| s.strip_prefix('/')) else {
                continue;
            };
            name
        };
        // A directory summarizes its descendants with the most significant mark.
        if let Some(name) = relative.split('/').next().filter(|n| !n.is_empty()) {
            marks
                .entry(name.to_owned())
                .and_modify(|m| *m = (*m).max(mark))
                .or_insert(mark);
        }
    }
    Some(marks)
}

#[derive(Default)]
pub(super) struct Listing {
    folder: PathBuf,
    seen: Option<(arke_core::Gen, u64)>,
    marks: Marks,
    task: Option<Task<()>>,
}

impl Listing {
    pub(super) fn invalidate(&mut self) {
        self.seen = None;
    }
}

impl Explorer {
    pub(super) fn refresh_git_status(&mut self, cx: &mut Context<Self>) {
        let Some(model) = self
            .model
            .as_ref()
            .filter(|m| m.complete && !self.search.mode)
        else {
            self.git_status = Listing::default();
            return;
        };
        let key = (model.generation, model.version);
        if self.git_status.folder != model.path.as_path() {
            self.git_status = Listing {
                folder: model.path.to_path_buf(),
                ..Listing::default()
            };
        }
        if self.git_status.seen == Some(key) {
            return;
        }
        self.git_status.seen = Some(key);
        let path = self.git_status.folder.clone();
        self.git_status.task = Some(cx.spawn(async move |this, cx| {
            // Coalesce bursts from the file watcher and rapid navigation.
            cx.background_executor()
                .timer(Duration::from_millis(180))
                .await;
            let folder = path.clone();
            let marks = cx
                .background_executor()
                .spawn(async move { read(&folder).unwrap_or_default() })
                .await;
            let _ = this.update(cx, |this, cx| {
                let listing = &mut this.git_status;
                if listing.seen == Some(key) && listing.folder == path && listing.marks != marks {
                    listing.marks = marks;
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn git_badge(&self, ix: usize, name: &str) -> Option<AnyElement> {
        if self.search.mode || self.tree_active() {
            return None;
        }
        let mark = self.git_status.marks.get(name)?;
        let (letter, label, color) = match mark {
            Mark::Added => ("A", t!("git.added"), theme::diff_unique()),
            Mark::Modified => ("M", t!("git.modified"), theme::diff_changed()),
            Mark::Untracked => ("?", t!("git.untracked"), theme::syncing()),
            Mark::Deleted => ("D", t!("git.deleted"), theme::danger()),
            Mark::Conflict => ("!", t!("git.conflict"), theme::danger()),
        };
        Some(
            div()
                .id(("git-status", ix))
                .debug_selector(move || format!("git-{letter}-{ix}"))
                .flex_none()
                .px(theme::s_4())
                .rounded(theme::r_4())
                .bg(theme::surface())
                .ui_font()
                .text_size(theme::fs_11())
                .font_weight(theme::FW_STRONG)
                .text_color(color)
                .child(letter)
                .tooltip_below(format!("Git · {label}"))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn local_status_is_read_only_scoped_and_respects_ignores() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        assert!(read(root).is_none());
        let repo = Repository::init(root).unwrap();
        let sub = root.join("Проект [1]");
        fs::create_dir(&sub).unwrap();
        fs::write(root.join(".gitignore"), "*.cache\n").unwrap();
        fs::write(sub.join("report.txt"), "before").unwrap();
        fs::write(root.join("clean.txt"), "untouched").unwrap();
        let mut index = repo.index().unwrap();
        for path in [".gitignore", "Проект [1]/report.txt", "clean.txt"] {
            index.add_path(Path::new(path)).unwrap();
        }
        index.write().unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let sig = git2::Signature::now("Arke Test", "arke@example.invalid").unwrap();
        repo.commit(Some("HEAD"), &sig, &sig, "fixture", &tree, &[])
            .unwrap();
        fs::write(sub.join("report.txt"), "changed contents").unwrap();
        fs::write(sub.join("tmp.cache"), "ignored").unwrap();
        fs::write(sub.join("new.txt"), "new").unwrap();
        fs::write(root.join("added.txt"), "staged").unwrap();
        index.add_path(Path::new("added.txt")).unwrap();
        index.write().unwrap();
        let before = fs::read(root.join(".git/index")).unwrap();
        let top = read(root).unwrap();
        assert_eq!(top.len(), 2, "{top:?}");
        assert_eq!(top["added.txt"], Mark::Added);
        assert_eq!(top["Проект [1]"], Mark::Modified);
        let nested = read(&sub).unwrap();
        assert_eq!(nested.len(), 2, "{nested:?}");
        assert_eq!(nested["report.txt"], Mark::Modified);
        assert_eq!(nested["new.txt"], Mark::Untracked);
        assert_eq!(fs::read(root.join(".git/index")).unwrap(), before);
        assert!(read(&root.join(".git")).is_none());
    }

    #[test]
    fn status_priority_and_network_exclusion() {
        assert_eq!(Mark::of(Status::CONFLICTED), Some(Mark::Conflict));
        assert_eq!(Mark::of(Status::WT_DELETED), Some(Mark::Deleted));
        assert_eq!(
            Mark::of(Status::INDEX_NEW | Status::WT_MODIFIED),
            Some(Mark::Added)
        );
        assert_eq!(Mark::of(Status::IGNORED), None);
        assert!(!local(Path::new("sftp://server/files")));
        #[cfg(windows)]
        assert!(!local(Path::new(r"\\server\share")));
    }
}
