//! One-way sync of ordinary Windows paths, including UNC shares. The preview
//! is immutable except for the user's selection. Nothing is deleted.
use arke_core::{
    compare::TIME_TOLERANCE,
    path::{key, key_within},
};
use std::{
    fs, io,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
    time::SystemTime,
};
use windows::{Win32::Storage::FileSystem::*, core::HSTRING};

#[derive(Default)]
pub(super) struct Progress {
    pub cancel: AtomicBool,
    pub done: AtomicUsize,
    pub current_bytes: std::sync::atomic::AtomicU64,
    #[cfg(test)]
    cancel_on_chunk: bool,
}

impl Progress {
    fn check(&self) -> io::Result<()> {
        if self.cancel.load(Relaxed) {
            Err(io::ErrorKind::Interrupted.into())
        } else {
            Ok(())
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Item {
    Folder,
    File(u64, SystemTime),
    Unsupported,
}

fn inspect(path: &Path) -> io::Result<Option<Item>> {
    let m = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    Ok(Some(
        if m.file_attributes() & (FILE_ATTRIBUTE_REPARSE_POINT.0 | FILE_ATTRIBUTE_OFFLINE.0) != 0 {
            Item::Unsupported
        } else if m.is_dir() {
            Item::Folder
        } else if m.is_file() {
            Item::File(m.len(), m.modified()?)
        } else {
            Item::Unsupported
        },
    ))
}

#[derive(Debug)]
pub(super) struct Row {
    pub path: PathBuf,
    pub selected: bool,
    source: Item,
    target: Option<Item>,
}

impl Row {
    pub(super) fn blocked(&self) -> bool {
        !matches!(
            (self.source, self.target),
            (Item::File(..), None | Some(Item::File(..))) | (Item::Folder, None)
        )
    }
    pub(super) fn replace(&self) -> bool {
        self.target.is_some()
    }
    pub(super) fn size(&self) -> u64 {
        if let Item::File(n, _) = self.source {
            n
        } else {
            0
        }
    }
    pub(super) fn folder(&self) -> bool {
        self.source == Item::Folder
    }
    pub(super) fn comparison(&self) -> Option<(u64, std::cmp::Ordering)> {
        if let (Item::File(_, a), Some(Item::File(n, b))) = (self.source, self.target) {
            Some((n, a.cmp(&b)))
        } else {
            None
        }
    }
}

#[derive(Debug)]
pub(super) struct Plan {
    from: PathBuf,
    to: PathBuf,
    pub rows: Vec<Row>,
}

fn stale(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("{} · {}", rust_i18n::t!("sync.changed"), path.display()),
    )
}

fn root(path: &Path) -> io::Result<PathBuf> {
    if !path.is_absolute()
        || arke_core::site::off_disk(path)
        || inspect(path)? != Some(Item::Folder)
    {
        return Err(stale(path));
    }
    fs::canonicalize(path)
}

impl Plan {
    pub(super) fn scan(from: &Path, to: &Path, progress: &Progress) -> io::Result<Self> {
        progress.check()?;
        let from = root(from)?;
        let to = root(to)?;
        let (a, b) = (key(&from), key(&to));
        if key_within(&a, &b) || key_within(&b, &a) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                rust_i18n::t!("sync.overlap").into_owned(),
            ));
        }
        let mut rows = Vec::new();
        let mut todo = vec![PathBuf::new()];
        while let Some(dir) = todo.pop() {
            progress.check()?;
            if inspect(&from.join(&dir))? != Some(Item::Folder) {
                return Err(stale(&dir));
            }
            let mut empty = true;
            for entry in fs::read_dir(from.join(&dir))? {
                progress.check()?;
                let entry = entry?;
                empty = false;
                let path = dir.join(entry.file_name());
                let source = inspect(&entry.path())?.ok_or_else(|| stale(&path))?;
                let target = inspect(&to.join(&path))?;
                match (source, target) {
                    (Item::Folder, None | Some(Item::Folder)) => {
                        todo.push(path);
                        continue;
                    }
                    (Item::File(n, a), Some(Item::File(m, b)))
                        if n == m
                            && a.duration_since(b)
                                .or_else(|_| b.duration_since(a))
                                .is_ok_and(|d| d <= TIME_TOLERANCE) =>
                    {
                        continue;
                    }
                    _ => {}
                }
                rows.push(Row {
                    path,
                    source,
                    target,
                    selected: target.is_none() && matches!(source, Item::File(..)),
                });
            }
            if empty && !dir.as_os_str().is_empty() && inspect(&to.join(&dir))?.is_none() {
                rows.push(Row {
                    path: dir,
                    source: Item::Folder,
                    target: None,
                    selected: true,
                });
            }
        }
        rows.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(Self { from, to, rows })
    }

    fn check(&self, row: &Row) -> io::Result<()> {
        for root in [&self.from, &self.to] {
            if inspect(root)? != Some(Item::Folder) {
                return Err(stale(root));
            }
        }
        if row.blocked() {
            return Err(stale(&row.path));
        }
        let mut a = self.from.clone();
        let mut b = self.to.clone();
        for component in row.path.parent().unwrap_or(Path::new("")).iter() {
            a.push(component);
            b.push(component);
            if inspect(&a)? != Some(Item::Folder)
                || !matches!(inspect(&b)?, None | Some(Item::Folder))
            {
                return Err(stale(&row.path));
            }
        }
        if inspect(&self.from.join(&row.path))? != Some(row.source)
            || inspect(&self.to.join(&row.path))? != row.target
        {
            return Err(stale(&row.path));
        }
        Ok(())
    }

    pub(super) fn apply(&self, progress: &Progress) -> io::Result<()> {
        progress.check()?;
        for path in [&self.from, &self.to] {
            if root(path)? != *path {
                return Err(stale(path));
            }
        }
        // Validate the entire selection before writing the first byte.
        let selected = || self.rows.iter().filter(|row| row.selected);
        for row in selected() {
            progress.check()?;
            self.check(row)?;
        }
        for row in selected() {
            progress.check()?;
            progress.current_bytes.store(0, Relaxed);
            self.copy(row, progress)
                .map_err(|e| io::Error::new(e.kind(), format!("{} · {e}", row.path.display())))?;
            progress.done.fetch_add(1, Relaxed);
        }
        Ok(())
    }

    fn copy(&self, row: &Row, progress: &Progress) -> io::Result<()> {
        self.check(row)?;
        let src = self.from.join(&row.path);
        let dst = self.to.join(&row.path);
        let parent = dst.parent().ok_or_else(|| stale(&dst))?;
        // Never recreate a disconnected root. Create missing descendants individually.
        let mut base = self.to.clone();
        for component in parent.strip_prefix(&self.to).map_err(|_| stale(parent))? {
            base.push(component);
            match inspect(&base)? {
                None => fs::create_dir(&base)?,
                Some(Item::Folder) => {}
                _ => return Err(stale(&base)),
            }
        }
        if row.folder() {
            return fs::create_dir(dst);
        }
        // Same-volume staging preserves the old version on interruption. CopyFile2
        // carries Windows alternate streams and allows cancellation between chunks.
        let temp = tempfile::Builder::new()
            .prefix(".arke-sync-")
            .tempdir_in(parent)?;
        let stage = temp.path().join("data");
        let params = COPYFILE2_EXTENDED_PARAMETERS {
            dwSize: std::mem::size_of::<COPYFILE2_EXTENDED_PARAMETERS>() as u32,
            dwCopyFlags: COPY_FILE_FAIL_IF_EXISTS,
            pProgressRoutine: Some(on_chunk),
            pvCallbackContext: std::ptr::from_ref(progress).cast_mut().cast(),
            ..Default::default()
        };
        // SAFETY: strings and progress remain alive throughout this synchronous call.
        unsafe {
            CopyFile2(
                &HSTRING::from(src.as_os_str()),
                &HSTRING::from(stage.as_os_str()),
                Some(&raw const params),
            )
        }
        .map_err(io::Error::other)?;
        progress.check()?;
        self.check(row)?;
        if fs::metadata(&stage)?.len() != row.size() {
            return Err(stale(&src));
        }
        progress.check()?;
        let flags = if row.replace() {
            MOVEFILE_REPLACE_EXISTING
        } else {
            MOVE_FILE_FLAGS(0)
        };
        // SAFETY: the two owned strings live through the call. A new file cannot
        // overwrite a name that appeared after the last check.
        unsafe {
            MoveFileExW(
                &HSTRING::from(stage.as_os_str()),
                &HSTRING::from(dst.as_os_str()),
                flags,
            )
        }
        .map_err(io::Error::other)
    }
}

unsafe extern "system" fn on_chunk(
    message: *const COPYFILE2_MESSAGE,
    context: *const std::ffi::c_void,
) -> COPYFILE2_MESSAGE_ACTION {
    // SAFETY: only called by CopyFile2 while the borrowed progress is alive.
    let progress = unsafe { &*context.cast::<Progress>() };
    // SAFETY: CopyFile2 supplies a live message and the tag identifies the union field.
    let message = unsafe { &*message };
    if message.Type == COPYFILE2_CALLBACK_CHUNK_FINISHED {
        let total = unsafe { message.Info.ChunkFinished.uliTotalBytesTransferred };
        progress.current_bytes.store(total, Relaxed);
        #[cfg(test)]
        if progress.cancel_on_chunk && total > 0 {
            progress.cancel.store(true, Relaxed);
        }
    }
    if progress.cancel.load(Relaxed) {
        COPYFILE2_PROGRESS_CANCEL
    } else {
        COPYFILE2_PROGRESS_CONTINUE
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    #[test]
    fn interrupted_replacement_keeps_original_and_cleans_stage() -> io::Result<()> {
        let a = tempdir()?;
        let b = tempdir()?;
        let length = 32 * 1024 * 1024;
        fs::write(a.path().join("project"), vec![42u8; length])?;
        fs::write(b.path().join("project"), b"original")?;
        let progress = Progress {
            cancel_on_chunk: true,
            ..Default::default()
        };
        let mut plan = Plan::scan(a.path(), b.path(), &progress)?;
        plan.rows[0].selected = true;
        assert!(plan.apply(&progress).is_err());
        assert!(progress.cancel.load(Relaxed));
        let transferred = progress.current_bytes.load(Relaxed);
        assert!(
            transferred > 0 && transferred < length as u64,
            "{transferred}"
        );
        assert_eq!(fs::read(b.path().join("project"))?, b"original");
        assert_eq!(fs::read_dir(b.path())?.count(), 1);
        Ok(())
    }
    #[test]
    fn recursive_selection_and_reverse_do_not_mirror_deletions() -> io::Result<()> {
        let a = tempdir()?;
        let b = tempdir()?;
        fs::create_dir_all(a.path().join("sub/empty"))?;
        fs::write(a.path().join("sub/new"), "new")?;
        fs::write(a.path().join("unselected"), "not copied")?;
        fs::write(a.path().join("conflict"), "replacement")?;
        fs::write(b.path().join("conflict"), "old")?;
        fs::write(b.path().join("destination-only"), "retain")?;
        let progress = Progress::default();
        let mut plan = Plan::scan(a.path(), b.path(), &progress)?;
        assert_eq!(plan.rows.len(), 4);
        for row in &mut plan.rows {
            if row.replace() {
                assert!(!row.selected);
            }
            if row.path == Path::new("unselected") {
                row.selected = false;
            }
        }
        plan.apply(&progress)?;
        assert_eq!(progress.done.load(Relaxed), 2);
        assert!(b.path().join("sub/empty").is_dir());
        assert_eq!(fs::read(b.path().join("sub/new"))?, b"new");
        assert!(!b.path().join("unselected").exists());
        assert_eq!(fs::read(b.path().join("conflict"))?, b"old");
        assert_eq!(fs::read(b.path().join("destination-only"))?, b"retain");
        let mut plan = Plan::scan(a.path(), b.path(), &progress)?;
        assert_eq!(plan.rows.len(), 2);
        for row in &mut plan.rows {
            row.selected = row.replace();
        }
        plan.apply(&progress)?;
        assert_eq!(fs::read(b.path().join("conflict"))?, b"replacement");
        let reverse = Plan::scan(b.path(), a.path(), &progress)?;
        assert_eq!(reverse.rows.len(), 1);
        reverse.apply(&progress)?;
        assert_eq!(fs::read(a.path().join("destination-only"))?, b"retain");
        Ok(())
    }

    #[test]
    fn stale_source_destination_and_lost_share_stop_before_writing() -> io::Result<()> {
        let a = tempdir()?;
        let base = tempdir()?;
        let b = base.path().join("mounted");
        fs::create_dir(&b)?;
        fs::write(a.path().join("first"), "a")?;
        fs::write(a.path().join("last"), "b")?;
        let progress = Progress::default();
        let plan = Plan::scan(a.path(), &b, &progress)?;
        fs::write(a.path().join("last"), "modified")?;
        assert!(plan.apply(&progress).is_err());
        assert!(!b.join("first").exists());
        let plan = Plan::scan(a.path(), &b, &progress)?;
        fs::write(b.join("last"), "appeared")?;
        assert!(plan.apply(&progress).is_err());
        assert_eq!(fs::read(b.join("last"))?, b"appeared");
        assert!(!b.join("first").exists());
        let plan = Plan::scan(a.path(), &b, &progress)?;
        fs::rename(&b, base.path().join("offline"))?;
        assert!(plan.apply(&progress).is_err());
        assert!(!b.exists());
        Ok(())
    }

    #[test]
    fn cancelled_and_incompatible_entries_never_replace() -> io::Result<()> {
        let a = tempdir()?;
        let b = tempdir()?;
        fs::write(a.path().join("blocked"), "file")?;
        fs::create_dir(b.path().join("blocked"))?;
        fs::write(a.path().join("x"), "new")?;
        let progress = Progress::default();
        assert!(Plan::scan(a.path(), a.path(), &progress).is_err());
        assert!(Plan::scan(b.path(), &b.path().join("blocked"), &progress).is_err());
        let plan = Plan::scan(a.path(), b.path(), &progress)?;
        assert!(plan.rows[0].blocked() && !plan.rows[0].selected);
        progress.cancel.store(true, Relaxed);
        assert!(Plan::scan(a.path(), b.path(), &progress).is_err());
        assert!(plan.apply(&progress).is_err());
        assert!(!b.path().join("x").exists());
        assert!(b.path().join("blocked").is_dir());
        Ok(())
    }
}
