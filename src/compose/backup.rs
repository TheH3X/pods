use std::fs;
use std::path::Path;
use std::path::PathBuf;

use anyhow::Context;
use anyhow::Result;
use chrono::Local;

use super::discovery;

/// Backup directory name inside the stack root.
const BACKUP_DIR: &str = ".stacks-backups";

/// Maximum number of backup snapshots to keep per stack.
const MAX_BACKUPS: usize = 10;

/// Create a timestamped snapshot of a stack's compose files.
///
/// The snapshot is a copy of all compose YAML files into:
/// `<stack_root>/.stacks-backups/<timestamp>/`
pub fn create_snapshot(stack_path: &Path) -> Result<PathBuf> {
    let timestamp = Local::now().format("%Y%m%d_%H%M%S").to_string();
    let backup_dir = stack_path.join(BACKUP_DIR).join(&timestamp);

    fs::create_dir_all(&backup_dir).with_context(|| {
        format!(
            "Failed to create backup directory: {}",
            backup_dir.display()
        )
    })?;

    // Copy compose files
    copy_compose_files(stack_path, &backup_dir)?;

    log::info!(
        "Created backup snapshot: {} -> {}",
        stack_path.display(),
        backup_dir.display()
    );

    // Prune old snapshots
    let _ = prune_old_snapshots(stack_path, MAX_BACKUPS);

    Ok(backup_dir)
}

/// Copy all compose files of the stack, and the `.env` files next to them, to the same place in the
/// other directory.
fn copy_compose_files(src: &Path, dest: &Path) -> Result<()> {
    let mut files: Vec<PathBuf> = discovery::source_files(src)
        .into_iter()
        .flat_map(|file| [file.with_file_name(".env"), file])
        .chain([src.join(".env")])
        .collect();
    files.sort();
    files.dedup();

    for src_file in files {
        // Included files may be outside of the stack. Those are never written.
        let Ok(relative) = src_file.strip_prefix(src) else {
            continue;
        };
        if !src_file.exists() {
            continue;
        }

        let dest_file = dest.join(relative);
        if let Some(dir) = dest_file.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::copy(&src_file, &dest_file).with_context(|| {
            format!(
                "Failed to copy {} to {}",
                src_file.display(),
                dest_file.display()
            )
        })?;
    }

    Ok(())
}

/// Prune old backup snapshots, keeping only the most recent `keep` snapshots.
pub fn prune_old_snapshots(stack_path: &Path, keep: usize) -> Result<()> {
    let backup_root = stack_path.join(BACKUP_DIR);
    if !backup_root.exists() {
        return Ok(());
    }

    let mut snapshots: Vec<PathBuf> = fs::read_dir(&backup_root)?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();

    // Sort by name (timestamp-based names sort chronologically)
    snapshots.sort();

    if snapshots.len() > keep {
        let to_remove = snapshots.len() - keep;
        for snapshot in snapshots.into_iter().take(to_remove) {
            log::info!("Pruning old backup: {}", snapshot.display());
            fs::remove_dir_all(&snapshot)
                .with_context(|| format!("Failed to remove old backup: {}", snapshot.display()))?;
        }
    }

    Ok(())
}

/// List all backup snapshots for a stack, newest first.
#[allow(dead_code)]
pub fn list_snapshots(stack_path: &Path) -> Result<Vec<PathBuf>> {
    let backup_root = stack_path.join(BACKUP_DIR);
    if !backup_root.exists() {
        return Ok(Vec::new());
    }

    let mut snapshots: Vec<PathBuf> = fs::read_dir(&backup_root)?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();

    snapshots.sort();
    snapshots.reverse(); // Newest first
    Ok(snapshots)
}

/// Restore a stack from a backup snapshot.
#[allow(dead_code)]
pub fn restore_snapshot(stack_path: &Path, snapshot_path: &Path) -> Result<()> {
    // First create a snapshot of the current state
    let _ = create_snapshot(stack_path);

    // Then copy backup files over current files
    copy_compose_files(snapshot_path, stack_path)?;

    log::info!(
        "Restored stack from snapshot: {} <- {}",
        stack_path.display(),
        snapshot_path.display()
    );

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use super::*;

    fn create_flat_stack(dir: &Path) {
        fs::write(
            dir.join("docker-compose.yml"),
            "services:\n  web:\n    image: nginx\n",
        )
        .unwrap();
    }

    #[test]
    fn test_create_snapshot_produces_backup_dir() {
        let tmp = TempDir::new().unwrap();
        create_flat_stack(tmp.path());

        let snapshot = create_snapshot(tmp.path()).unwrap();
        assert!(snapshot.exists());
        assert!(snapshot.is_dir());
        // The snapshot dir must be inside .stacks-backups/
        assert!(snapshot.parent().unwrap().ends_with(BACKUP_DIR));
    }

    #[test]
    fn test_create_snapshot_copies_compose_file() {
        let tmp = TempDir::new().unwrap();
        create_flat_stack(tmp.path());

        let snapshot = create_snapshot(tmp.path()).unwrap();
        assert!(snapshot.join("docker-compose.yml").exists());
    }

    #[test]
    fn test_snapshot_has_included_files() {
        let tmp = TempDir::new().unwrap();
        let stack = tmp.path().join("stack");
        for (file, content) in [
            ("compose.yaml", "include: [web/app.yml, ../shared.yml]"),
            ("web/app.yml", "services: { web: { image: x } }"),
            ("web/.env", "A=1"),
            ("../shared.yml", "services: { db: { image: x } }"),
        ] {
            let path = stack.join(file);
            fs::create_dir_all(stack.join("web")).unwrap();
            fs::write(path, content).unwrap();
        }

        let snapshot = create_snapshot(&stack).unwrap();
        for file in ["compose.yaml", "web/app.yml", "web/.env"] {
            assert!(snapshot.join(file).exists(), "{file}");
        }
    }

    #[test]
    fn test_list_snapshots_newest_first() {
        let tmp = TempDir::new().unwrap();
        create_flat_stack(tmp.path());

        // Create two snapshots (the timestamp has second precision so we sleep)
        let s1 = create_snapshot(tmp.path()).unwrap();
        std::thread::sleep(std::time::Duration::from_secs(1));
        let s2 = create_snapshot(tmp.path()).unwrap();

        let snapshots = list_snapshots(tmp.path()).unwrap();
        assert_eq!(snapshots.len(), 2);
        // Newest first → s2 before s1
        assert_eq!(snapshots[0], s2);
        assert_eq!(snapshots[1], s1);
    }

    #[test]
    fn test_prune_keeps_max_snapshots() {
        let tmp = TempDir::new().unwrap();
        create_flat_stack(tmp.path());

        // Create 3 snapshots, but keep only 2
        for _ in 0..3 {
            create_snapshot(tmp.path()).unwrap();
            std::thread::sleep(std::time::Duration::from_secs(1));
        }

        prune_old_snapshots(tmp.path(), 2).unwrap();
        let remaining = list_snapshots(tmp.path()).unwrap();
        assert_eq!(remaining.len(), 2);
    }

    #[test]
    fn test_list_snapshots_empty_when_no_backups() {
        let tmp = TempDir::new().unwrap();
        let snapshots = list_snapshots(tmp.path()).unwrap();
        assert!(snapshots.is_empty());
    }
}
