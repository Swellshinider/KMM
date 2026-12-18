//! Managed screenshot directory: collision-free `kmm-*.png` naming, symlink-safe scanning,
//! retention selection, `kmm clean`, and opportunistic auto-prune.

use std::{
    ffi::OsString,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::atomic::Ordering,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::Serialize;

use super::{EffectiveConfig, FILENAME_SEQ, RetentionPolicy, load_effective_config};
use crate::cancel::CancelFlag;

const MANAGED_PREFIX: &str = "kmm-";
const MANAGED_SUFFIX: &str = ".png";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub(crate) struct DirUsage {
    pub files: usize,
    pub bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CleanMode {
    All,
    Policy(RetentionPolicy),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct CleanFileEntry {
    pub path: String,
    pub bytes: u64,
    pub age_secs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct CleanReport {
    pub dir: String,
    pub dry_run: bool,
    pub removed_files: usize,
    pub removed_bytes: u64,
    pub remaining_files: usize,
    pub remaining_bytes: u64,
    pub files: Vec<CleanFileEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ManagedFile {
    pub(super) path: PathBuf,
    pub(super) file_name: OsString,
    pub(super) bytes: u64,
    pub(super) modified: SystemTime,
}

/// Checks that a filename belongs to KMM's managed screenshot naming convention (`kmm-*.png`).
pub(crate) fn is_managed_filename(name: &str) -> bool {
    name.starts_with(MANAGED_PREFIX)
        && name.ends_with(MANAGED_SUFFIX)
        && name.len() > MANAGED_PREFIX.len() + MANAGED_SUFFIX.len()
}

fn sanitize_slug(raw: &str) -> String {
    let mut slug: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    if slug.is_empty() {
        slug.push_str("shot");
    }
    slug
}

fn ensure_dir_not_symlink(dir: &Path) -> Result<(), String> {
    match fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(format!(
                    "Managed screenshot directory '{}' must not be a symlink",
                    dir.display()
                ));
            }
            if !meta.file_type().is_dir() {
                return Err(format!(
                    "Managed screenshot path '{}' is not a directory",
                    dir.display()
                ));
            }
            Ok(())
        }
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!(
            "Cannot inspect managed screenshot directory '{}': {err}",
            dir.display()
        )),
    }
}

/// Creates the managed screenshot directory if needed and returns a collision-free `kmm-*.png` path.
pub(crate) fn allocate_managed_path(dir: &Path, target_slug: &str) -> Result<PathBuf, String> {
    ensure_dir_not_symlink(dir)?;
    fs::create_dir_all(dir).map_err(|err| {
        format!(
            "Cannot create managed screenshot directory '{}': {err}",
            dir.display()
        )
    })?;
    ensure_dir_not_symlink(dir)?;
    let unix_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_millis();
    let slug = sanitize_slug(target_slug);
    let pid = std::process::id();
    let seq = FILENAME_SEQ.fetch_add(1, Ordering::Relaxed);
    let filename = format!("{MANAGED_PREFIX}{unix_ms}-{slug}-{pid}-{seq:06}{MANAGED_SUFFIX}");
    Ok(dir.join(filename))
}

fn scan_managed_files(dir: &Path, cancel: &CancelFlag) -> Result<Vec<ManagedFile>, String> {
    if cancel.is_cancelled() {
        return Err("Operation cancelled".into());
    }
    ensure_dir_not_symlink(dir)?;
    let read_dir = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => {
            return Err(format!(
                "Cannot read managed screenshot directory '{}': {err}",
                dir.display()
            ));
        }
    };

    let mut files = Vec::new();
    for entry_res in read_dir {
        if cancel.is_cancelled() {
            return Err("Operation cancelled".into());
        }
        let entry = match entry_res {
            Ok(e) => e,
            Err(err) if err.kind() == ErrorKind::NotFound => continue,
            Err(err) => {
                return Err(format!(
                    "Cannot read entry in managed screenshot directory '{}': {err}",
                    dir.display()
                ));
            }
        };
        let file_name = entry.file_name();
        let Some(name_str) = file_name.to_str() else {
            continue;
        };
        if !is_managed_filename(name_str) {
            continue;
        }
        let path = entry.path();
        // Use symlink_metadata so we never follow symlinks outside the managed dir.
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(err) if err.kind() == ErrorKind::NotFound => continue,
            Err(err) => {
                return Err(format!(
                    "Cannot inspect managed screenshot '{}': {err}",
                    path.display()
                ));
            }
        };
        if !meta.file_type().is_file() {
            continue;
        }
        let modified = meta.modified().unwrap_or(UNIX_EPOCH);
        files.push(ManagedFile {
            path,
            file_name,
            bytes: meta.len(),
            modified,
        });
    }

    // Oldest first, with deterministic filename tie-breaker.
    files.sort_by(|a, b| {
        a.modified
            .cmp(&b.modified)
            .then_with(|| a.file_name.cmp(&b.file_name))
    });
    Ok(files)
}

pub(crate) fn managed_dir_usage(dir: &Path, cancel: &CancelFlag) -> Result<DirUsage, String> {
    let files = scan_managed_files(dir, cancel)?;
    let bytes = files
        .iter()
        .fold(0u64, |acc, f| acc.saturating_add(f.bytes));
    Ok(DirUsage {
        files: files.len(),
        bytes,
    })
}

pub(super) fn select_candidates(
    files: &[ManagedFile],
    mode: CleanMode,
    now: SystemTime,
    exclude_file_name: Option<&std::ffi::OsStr>,
) -> Vec<bool> {
    let mut marked = vec![false; files.len()];
    let is_excluded = |f: &ManagedFile| exclude_file_name.is_some_and(|ex| f.file_name == ex);

    match mode {
        CleanMode::All => {
            for (idx, file) in files.iter().enumerate() {
                if !is_excluded(file) {
                    marked[idx] = true;
                }
            }
        }
        CleanMode::Policy(policy) => {
            // Pass 1: age limit (strictly older than max_age_secs).
            if let Some(max_age_secs) = policy.max_age_secs {
                let max_age = Duration::from_secs(max_age_secs);
                for (idx, file) in files.iter().enumerate() {
                    if !is_excluded(file)
                        && now.duration_since(file.modified).unwrap_or(Duration::ZERO) > max_age
                    {
                        marked[idx] = true;
                    }
                }
            }

            // Pass 2: file count limit (oldest non-excluded remaining files removed first).
            if let Some(max_files) = policy.max_files {
                let mut remaining_count = marked.iter().filter(|m| !**m).count();
                for (idx, file) in files.iter().enumerate() {
                    if remaining_count <= max_files {
                        break;
                    }
                    if !marked[idx] && !is_excluded(file) {
                        marked[idx] = true;
                        remaining_count -= 1;
                    }
                }
            }

            // Pass 3: total size limit (oldest non-excluded remaining files removed first).
            if let Some(max_bytes) = policy.max_bytes {
                let mut remaining_bytes: u64 = files
                    .iter()
                    .enumerate()
                    .filter(|(idx, _)| !marked[*idx])
                    .fold(0u64, |acc, (_, f)| acc.saturating_add(f.bytes));
                for (idx, file) in files.iter().enumerate() {
                    if remaining_bytes <= max_bytes {
                        break;
                    }
                    if !marked[idx] && !is_excluded(file) {
                        marked[idx] = true;
                        remaining_bytes = remaining_bytes.saturating_sub(file.bytes);
                    }
                }
            }
        }
    }

    marked
}

/// Runs explicit cleanup (`kmm clean`). Respects `cancel` and fails if any candidate cannot be deleted (ignoring `NotFound`).
pub(crate) fn clean_managed_dir(
    dir: &Path,
    mode: CleanMode,
    dry_run: bool,
    cancel: &CancelFlag,
) -> Result<CleanReport, String> {
    clean_managed_dir_at(dir, mode, dry_run, SystemTime::now(), None, cancel)
}

fn clean_managed_dir_at(
    dir: &Path,
    mode: CleanMode,
    dry_run: bool,
    now: SystemTime,
    exclude: Option<&Path>,
    cancel: &CancelFlag,
) -> Result<CleanReport, String> {
    let files = scan_managed_files(dir, cancel)?;
    let exclude_name = exclude.and_then(|p| p.file_name());
    let marked = select_candidates(&files, mode, now, exclude_name);

    let mut removed = Vec::new();
    let mut removed_bytes = 0u64;
    let mut remaining_files = 0usize;
    let mut remaining_bytes = 0u64;
    let mut errors = Vec::new();

    for (file, should_remove) in files.into_iter().zip(marked) {
        if cancel.is_cancelled() {
            return Err("Operation cancelled".into());
        }
        if !should_remove {
            remaining_files += 1;
            remaining_bytes = remaining_bytes.saturating_add(file.bytes);
            continue;
        }
        let age_secs = now
            .duration_since(file.modified)
            .unwrap_or(Duration::ZERO)
            .as_secs();
        if dry_run {
            removed_bytes = removed_bytes.saturating_add(file.bytes);
            removed.push(CleanFileEntry {
                path: file.path.display().to_string(),
                bytes: file.bytes,
                age_secs,
            });
            continue;
        }
        match fs::remove_file(&file.path) {
            Ok(()) => {
                removed_bytes = removed_bytes.saturating_add(file.bytes);
                removed.push(CleanFileEntry {
                    path: file.path.display().to_string(),
                    bytes: file.bytes,
                    age_secs,
                });
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {
                // Concurrent cleanup already removed this file.
            }
            Err(err) => {
                errors.push(format!("'{}': {err}", file.path.display()));
            }
        }
    }

    if !errors.is_empty() {
        let prefix = if removed.is_empty() {
            format!("Failed to delete {} screenshot(s)", errors.len())
        } else {
            format!(
                "Deleted {} screenshot(s), but failed to delete {}",
                removed.len(),
                errors.len()
            )
        };
        return Err(format!("{prefix}: {}", errors.join("; ")));
    }

    Ok(CleanReport {
        dir: dir.display().to_string(),
        dry_run,
        removed_files: removed.len(),
        removed_bytes,
        remaining_files,
        remaining_bytes,
        files: removed,
    })
}

/// Opportunistic best-effort auto-prune run after saving a managed screenshot.
/// Never deletes `exclude` (the newly captured file), stops immediately on `cancel`,
/// and never fails the capture itself; returns `(removed_files, warnings)`.
pub(crate) fn auto_prune_best_effort(
    dir: &Path,
    policy: RetentionPolicy,
    exclude: &Path,
    cancel: &CancelFlag,
) -> (usize, Vec<String>) {
    if cancel.is_cancelled()
        || (policy.max_age_secs.is_none()
            && policy.max_files.is_none()
            && policy.max_bytes.is_none())
    {
        return (0, Vec::new());
    }
    let files = match scan_managed_files(dir, cancel) {
        Ok(files) => files,
        Err(_) if cancel.is_cancelled() => return (0, Vec::new()),
        Err(err) => return (0, vec![format!("auto-prune skipped: {err}")]),
    };
    let now = SystemTime::now();
    let exclude_name = exclude.file_name();
    let marked = select_candidates(&files, CleanMode::Policy(policy), now, exclude_name);

    let mut removed_count = 0usize;
    let mut warnings = Vec::new();
    for (file, should_remove) in files.into_iter().zip(marked) {
        if cancel.is_cancelled() {
            break;
        }
        if !should_remove {
            continue;
        }
        match fs::remove_file(&file.path) {
            Ok(()) => removed_count += 1,
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => warnings.push(format!(
                "auto-prune could not remove '{}': {err}",
                file.path.display()
            )),
        }
    }
    (removed_count, warnings)
}

pub(crate) fn app_slug(id: impl std::fmt::Display) -> String {
    format!("app-{id}")
}

pub(crate) fn monitor_slug(id: impl std::fmt::Display) -> String {
    format!("mon-{id}")
}

/// Picks the capture destination: the explicit user-owned path, or a fresh managed path (plus the
/// effective config that governs its later auto-prune).
pub(crate) fn prepare_output(
    explicit: Option<PathBuf>,
    slug: &str,
) -> Result<(PathBuf, Option<EffectiveConfig>), String> {
    match explicit {
        Some(path) => Ok((path, None)),
        None => {
            let cfg = load_effective_config()?;
            let path = allocate_managed_path(&cfg.dir, slug)?;
            Ok((path, Some(cfg)))
        }
    }
}

/// Auto-prunes after a managed capture, warning on stderr. `None` when nothing was managed or
/// the file is missing; otherwise the number of pruned files.
pub(crate) fn prune_after_capture(
    cfg: Option<&EffectiveConfig>,
    path: &Path,
    cancel: &CancelFlag,
) -> Option<usize> {
    let cfg = cfg.filter(|_| path.exists())?;
    let (removed, warnings) = auto_prune_best_effort(&cfg.dir, cfg.policy, path, cancel);
    for warning in warnings {
        eprintln!("WARN: {warning}");
    }
    Some(removed)
}
