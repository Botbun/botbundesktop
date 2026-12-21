//! One-time move to BotBun's own data folder.
//!
//! Builds before 1.0.0 used a different identifier (`OLD_ID`), so their data
//! lives in `%APPDATA%\<OLD_ID>` and their window settings in
//! `%LOCALAPPDATA%\<OLD_ID>`. BotBun's identifier is `NEW_ID`. Without this,
//! an upgraded install would start empty: no agents, no Agent Wallet, no
//! accepted terms.
//!
//! Runs before Tauri starts, so nothing has the database open yet. It copies
//! rather than moves: the old folder stays as it was, as a backup, and the
//! copy only happens while the new folder does not exist yet.

use std::fs;
use std::path::Path;

pub const OLD_ID: &str = "ai.keviro.hyperliquid";
pub const NEW_ID: &str = "app.botbun.desktop";

/// The database file name before and after the rename.
pub const OLD_DB: &str = "keviro.db";
pub const NEW_DB: &str = "botbun.db";

pub fn run() {
    if let Ok(roaming) = std::env::var("APPDATA") {
        let old = Path::new(&roaming).join(OLD_ID);
        let new = Path::new(&roaming).join(NEW_ID);
        if old.is_dir() && !new.exists() {
            if let Err(e) = copy_dir(&old, &new) {
                eprintln!("could not copy the old data folder: {e}");
                // A half-made folder would stop the next launch from trying
                // again, so it goes.
                let _ = fs::remove_dir_all(&new);
            }
        }
        rename_db(&new);
    }

    // Window settings (theme, panel layout) live in the WebView's local
    // storage. Only that folder is copied: the rest of EBWebView is cache.
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let part = Path::new("EBWebView").join("Default").join("Local Storage");
        let old = Path::new(&local).join(OLD_ID).join(&part);
        let new_root = Path::new(&local).join(NEW_ID);
        if old.is_dir() && !new_root.exists() {
            let _ = copy_dir(&old, &new_root.join(&part));
        }
    }
}

/// `OLD_DB` becomes `NEW_DB`, together with its WAL and shared-memory
/// files: a SQLite database without its WAL loses the writes still in it.
pub fn rename_db(dir: &Path) {
    if dir.join(NEW_DB).exists() || !dir.join(OLD_DB).exists() {
        return;
    }
    for suffix in ["", "-wal", "-shm"] {
        let from = dir.join(format!("{OLD_DB}{suffix}"));
        if from.exists() {
            let _ = fs::rename(&from, dir.join(format!("{NEW_DB}{suffix}")));
        }
    }
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("botbun-migrate-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn the_database_and_its_wal_are_renamed_together() {
        let d = temp("rename");
        for suffix in ["", "-wal", "-shm"] {
            fs::write(d.join(format!("{OLD_DB}{suffix}")), suffix).unwrap();
        }
        rename_db(&d);
        assert_eq!(fs::read_to_string(d.join(NEW_DB)).unwrap(), "");
        assert_eq!(fs::read_to_string(d.join(format!("{NEW_DB}-wal"))).unwrap(), "-wal");
        assert!(d.join(format!("{NEW_DB}-shm")).exists());
        assert!(!d.join(OLD_DB).exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn an_existing_botbun_database_is_never_overwritten() {
        let d = temp("keep");
        fs::write(d.join(OLD_DB), "old").unwrap();
        fs::write(d.join(NEW_DB), "new").unwrap();
        rename_db(&d);
        assert_eq!(fs::read_to_string(d.join(NEW_DB)).unwrap(), "new");
        assert!(d.join(OLD_DB).exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_folder_is_copied_with_its_subfolders() {
        let d = temp("copy");
        fs::create_dir_all(d.join("from/sub")).unwrap();
        fs::write(d.join("from/a.txt"), "a").unwrap();
        fs::write(d.join("from/sub/b.txt"), "b").unwrap();
        copy_dir(&d.join("from"), &d.join("to")).unwrap();
        assert_eq!(fs::read_to_string(d.join("to/sub/b.txt")).unwrap(), "b");
        assert!(d.join("from/a.txt").exists(), "the old folder stays");
        let _ = fs::remove_dir_all(&d);
    }
}
