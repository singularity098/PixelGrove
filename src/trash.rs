//! Trash: deleted media is moved into a hidden `.pixelgrove-trash` folder on the same
//! volume (so nothing is copied), can be restored to where it was, and is removed for
//! good after [`RETENTION`].

use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Context, Result};
use rusqlite::{Connection, params};

use crate::scanner::{self, Excludes, Returning};

/// Hidden, so the scanner skips it.
pub const TRASH_DIR: &str = ".pixelgrove-trash";
pub const RETENTION: Duration = Duration::from_secs(30 * 24 * 3600);

/// Why a file couldn't be moved.
#[derive(Debug, PartialEq)]
pub enum MoveError {
    /// The volume is mounted read-only or we lack permission.
    ReadOnly,
    /// The file is no longer where the index says.
    Missing,
}

/// Where `original` (inside `root`) can go in the trash, best place first: a trash folder
/// at the top of its volume (the media folder itself, or a volume mounted inside it), or
/// failing that in the folders between there and the file, down to the file's own. Each
/// mirrors the folder structure below it, so trashed files are easy to find by hand.
fn trash_locations(root: &Path, original: &Path) -> Vec<PathBuf> {
    let folder = original.parent().unwrap_or(root);
    let device = |dir: &Path| std::fs::metadata(dir).map(|m| m.dev()).ok();
    let volume = device(folder);
    let mut homes: Vec<&Path> = folder
        .ancestors()
        .take_while(|dir| dir.starts_with(root) && device(dir) == volume)
        .collect();
    homes.reverse();
    if homes.is_empty() {
        homes.push(folder);
    }
    homes
        .into_iter()
        .map(|home| {
            home.join(TRASH_DIR)
                .join(original.strip_prefix(home).unwrap_or(original))
        })
        .collect()
}

/// Held while a free name is picked and taken, so two moves at the same moment can't pick
/// the same one and overwrite each other's file.
static NAMING: Mutex<()> = Mutex::new(());

/// Renames `from` to [`unused_path`]`(to)`. Returns the name it got.
pub(crate) fn rename_to_unused(from: &Path, to: &Path) -> io::Result<PathBuf> {
    let _naming = NAMING.lock().unwrap_or_else(PoisonError::into_inner);
    let to = unused_path(to);
    std::fs::rename(from, &to)?;
    Ok(to)
}

/// Creates an empty file at [`unused_path`]`(path)`. Returns the name it got.
pub(crate) fn create_unused(path: &Path) -> io::Result<PathBuf> {
    let _naming = NAMING.lock().unwrap_or_else(PoisonError::into_inner);
    let path = unused_path(path);
    std::fs::File::create_new(&path)?;
    Ok(path)
}

/// `path`, or `name (2).ext`, `name (3).ext`, … if it already exists.
fn unused_path(path: &Path) -> PathBuf {
    if !path.exists() {
        return path.to_path_buf();
    }
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let ext = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    (2..)
        .map(|n| path.with_file_name(format!("{stem} ({n}){ext}")))
        .find(|candidate| !candidate.exists())
        .expect("some suffix is free")
}

/// Moves `from` to `to` (or a numbered name if that's taken), creating `to`'s folder.
fn move_file(from: &Path, to: &Path) -> io::Result<PathBuf> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    rename_to_unused(from, to)
}

/// Moves `original` to the first of its [`trash_locations`] that works. The top of the
/// volume may not: in Docker `/media` can be a folder of the container's own that only
/// root may write to, with the libraries mounted below it.
fn move_into_trash(root: &Path, original: &Path) -> io::Result<PathBuf> {
    let mut last = io::Error::from(io::ErrorKind::NotFound);
    for target in trash_locations(root, original) {
        match move_file(original, &target) {
            Ok(path) => return Ok(path),
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::PermissionDenied
                        | io::ErrorKind::ReadOnlyFilesystem
                        | io::ErrorKind::CrossesDevices
                ) =>
            {
                last = err;
            }
            Err(err) => return Err(err),
        }
    }
    Err(last)
}

fn classify(err: &io::Error) -> Option<MoveError> {
    match err.kind() {
        io::ErrorKind::NotFound => Some(MoveError::Missing),
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => {
            Some(MoveError::ReadOnly)
        }
        _ => None,
    }
}

/// Media details captured when it's trashed, for listing and restoring.
pub struct Trashed<'a> {
    pub media_id: i64,
    pub root_id: i64,
    pub root: &'a Path,
    pub original: &'a Path,
    pub name: &'a str,
    pub kind: &'a str,
    pub size: i64,
    pub mtime: i64,
    pub taken_at: i64,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub orientation: Option<u16>,
    pub duration_ms: Option<i64>,
    pub deleted_by: i64,
}

/// Moves the file into the trash and records it, with its favorites and hidden marks.
/// The caller drops it from the index.
pub fn move_to_trash(
    conn: &mut Connection,
    item: &Trashed,
) -> Result<std::result::Result<i64, MoveError>> {
    // Read before the file goes: a scan could drop the entry (and them) right after.
    let marks: Vec<(String, Option<i64>, i64)> = conn
        .prepare(
            "SELECT 'favorite', user_id, created_at FROM favorites WHERE media_id = ?1
             UNION ALL SELECT 'hidden', user_id, created_at FROM hidden WHERE media_id = ?1",
        )?
        .query_map([item.media_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let moved = match move_into_trash(item.root, item.original) {
        Ok(path) => path,
        Err(err) => return classified(err),
    };
    let tx = conn.transaction()?;
    tx.execute(
        "INSERT INTO trash (root_id, original_path, trash_path, name, kind, size, mtime,
             taken_at, width, height, orientation, duration_ms, deleted_at, deleted_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        params![
            item.root_id,
            path_str(item.original)?,
            path_str(&moved)?,
            item.name,
            item.kind,
            item.size,
            item.mtime,
            item.taken_at,
            item.width,
            item.height,
            item.orientation,
            item.duration_ms,
            crate::auth::now(),
            item.deleted_by,
        ],
    )?;
    let id = tx.last_insert_rowid();
    for (mark, user_id, created_at) in marks {
        tx.execute(
            "INSERT INTO trash_marks (trash_id, mark, user_id, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![id, mark, user_id, created_at],
        )?;
    }
    tx.commit()?;
    Ok(Ok(id))
}

fn classified<T>(err: io::Error) -> Result<std::result::Result<T, MoveError>> {
    match classify(&err) {
        Some(kind) => Ok(Err(kind)),
        None => Err(err).context("moving file"),
    }
}

#[derive(Debug, Clone)]
pub struct TrashItem {
    pub id: i64,
    pub root_id: i64,
    pub original_path: String,
    pub trash_path: String,
    pub name: String,
    pub kind: String,
    pub size: i64,
    pub mtime: i64,
    pub taken_at: i64,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub orientation: Option<u16>,
    pub duration_ms: Option<i64>,
    pub deleted_at: i64,
}

const TRASH_COLUMNS: &str = "id, original_path, trash_path, name, kind, size, mtime, taken_at,
     width, height, orientation, duration_ms, deleted_at, root_id";

fn item_from_row(r: &rusqlite::Row) -> rusqlite::Result<TrashItem> {
    Ok(TrashItem {
        id: r.get(0)?,
        original_path: r.get(1)?,
        trash_path: r.get(2)?,
        name: r.get(3)?,
        kind: r.get(4)?,
        size: r.get(5)?,
        mtime: r.get(6)?,
        taken_at: r.get(7)?,
        width: r.get(8)?,
        height: r.get(9)?,
        orientation: r.get(10)?,
        duration_ms: r.get(11)?,
        deleted_at: r.get(12)?,
        root_id: r.get(13)?,
    })
}

/// Trashed items (or just the one with `id`), most recently deleted first. `hidden` is
/// the condition choosing the hidden marks that apply to the user asking (see
/// [`crate::auth::Hidden`]): items with one are left out.
pub fn list(conn: &Connection, hidden: Option<&str>, id: Option<i64>) -> Result<Vec<TrashItem>> {
    let not_hidden = hidden.map_or("1".to_string(), |rule| {
        format!(
            "NOT EXISTS (SELECT 1 FROM trash_marks
                         WHERE trash_id = trash.id AND mark = 'hidden' AND {rule})"
        )
    });
    Ok(conn
        .prepare(&format!(
            "SELECT {TRASH_COLUMNS} FROM trash WHERE {not_hidden} AND (?1 IS NULL OR id = ?1)
             ORDER BY deleted_at DESC, id DESC"
        ))?
        .query_map([id], item_from_row)?
        .collect::<rusqlite::Result<_>>()?)
}

/// Moves a trashed file back, with its favorites and hidden marks. Returns where it went
/// (with a numbered name if something new took its place); the caller rescans that folder.
pub fn restore(
    conn: &mut Connection,
    item: &TrashItem,
    root: &Path,
    excludes: &Excludes,
) -> Result<std::result::Result<PathBuf, MoveError>> {
    let restored = match move_file(Path::new(&item.trash_path), Path::new(&item.original_path)) {
        Ok(path) => path,
        Err(err) => return classified(err),
    };
    let tx = conn.transaction()?;
    // The marks go on before the scan shows the item to anyone.
    let returning = Returning {
        kind: &item.kind,
        taken_at: item.taken_at,
        width: item.width,
        height: item.height,
        orientation: item.orientation,
        duration_ms: item.duration_ms,
    };
    if let Some(media_id) =
        scanner::add_unscanned(&tx, (item.root_id, root), &restored, &returning, excludes)?
    {
        tx.execute(
            "INSERT OR IGNORE INTO favorites (user_id, media_id, created_at)
             SELECT user_id, ?1, created_at FROM trash_marks
             WHERE trash_id = ?2 AND mark = 'favorite'",
            [media_id, item.id],
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO hidden (user_id, media_id, created_at)
             SELECT user_id, ?1, created_at FROM trash_marks
             WHERE trash_id = ?2 AND mark = 'hidden'",
            [media_id, item.id],
        )?;
    }
    tx.execute("DELETE FROM trash WHERE id = ?1", [item.id])?;
    tx.commit()?;
    Ok(Ok(restored))
}

/// Deletes a library file for good (Delete, as opposed to Move to trash). The caller
/// rescans its folder so the index drops it.
pub fn delete_file(path: &Path) -> Result<std::result::Result<(), MoveError>> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(Ok(())),
        Err(err) => classified(err),
    }
}

/// Deletes a trashed file for good. A file that's already gone just drops its record.
pub fn delete_forever(conn: &Connection, item: &TrashItem) -> Result<Result<(), MoveError>> {
    match std::fs::remove_file(&item.trash_path) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return classified(err),
    }
    conn.execute("DELETE FROM trash WHERE id = ?1", [item.id])?;
    Ok(Ok(()))
}

/// Deletes items trashed more than [`RETENTION`] ago. Returns how many were removed.
pub fn purge_expired(conn: &Connection) -> Result<usize> {
    let cutoff = crate::auth::now() - RETENTION.as_secs() as i64;
    let expired: Vec<TrashItem> = conn
        .prepare(&format!(
            "SELECT {TRASH_COLUMNS} FROM trash WHERE deleted_at <= ?1"
        ))?
        .query_map([cutoff], item_from_row)?
        .collect::<rusqlite::Result<_>>()?;
    let mut removed = 0;
    for item in &expired {
        match delete_forever(conn, item)? {
            Ok(()) => removed += 1,
            Err(err) => {
                tracing::warn!(path = %item.trash_path, ?err, "couldn't purge trashed file")
            }
        }
    }
    Ok(removed)
}

fn path_str(path: &Path) -> Result<&str> {
    path.to_str()
        .with_context(|| format!("path is not valid UTF-8: {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;

    struct Fixture {
        _dir: tempfile::TempDir,
        media: tempfile::TempDir,
        db: Db,
        root_id: i64,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let media = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("t.db")).unwrap();
        let roots = crate::scanner::sync_roots(&db, &[media.path().to_path_buf()]).unwrap();
        Fixture {
            root_id: roots[0].0,
            _dir: dir,
            media,
            db,
        }
    }

    fn trash(fx: &Fixture, relative: &str) -> std::result::Result<i64, MoveError> {
        let original = fx.media.path().join(relative);
        let mut conn = fx.db.conn().unwrap();
        conn.execute(
            "INSERT OR IGNORE INTO users (id, username, password_hash, role, created_at)
             VALUES (1, 'u', 'x', 'admin', 0)",
            [],
        )
        .unwrap();
        move_to_trash(
            &mut conn,
            &Trashed {
                media_id: 0,
                root_id: fx.root_id,
                root: fx.media.path(),
                original: &original,
                name: original.file_name().unwrap().to_str().unwrap(),
                kind: "image",
                size: 1,
                mtime: 0,
                taken_at: 0,
                width: None,
                height: None,
                orientation: None,
                duration_ms: None,
                deleted_by: 1,
            },
        )
        .unwrap()
    }

    fn get(conn: &Connection, id: i64) -> Option<TrashItem> {
        list(conn, None, Some(id)).unwrap().pop()
    }

    fn put_back(fx: &Fixture, item: &TrashItem) -> PathBuf {
        let excludes = Excludes::new(&[]).unwrap();
        restore(&mut fx.db.conn().unwrap(), item, fx.media.path(), &excludes)
            .unwrap()
            .unwrap()
    }

    fn write(fx: &Fixture, relative: &str, contents: &str) {
        let path = fx.media.path().join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    }

    #[test]
    fn trash_and_restore_round_trip() {
        let fx = fixture();
        write(&fx, "a/photo.jpg", "one");
        let id = trash(&fx, "a/photo.jpg").unwrap();
        assert!(!fx.media.path().join("a/photo.jpg").exists());
        let trashed = fx.media.path().join(".pixelgrove-trash/a/photo.jpg");
        assert_eq!(std::fs::read_to_string(&trashed).unwrap(), "one");

        let conn = fx.db.conn().unwrap();
        let item = get(&conn, id).unwrap();
        let restored = put_back(&fx, &item);
        assert_eq!(restored, fx.media.path().join("a/photo.jpg"));
        assert!(get(&conn, id).is_none());
    }

    #[test]
    fn name_clashes_get_numbered() {
        let fx = fixture();
        write(&fx, "a/photo.jpg", "one");
        trash(&fx, "a/photo.jpg").unwrap();
        write(&fx, "a/photo.jpg", "two");
        let second = trash(&fx, "a/photo.jpg").unwrap();
        assert!(
            fx.media
                .path()
                .join(".pixelgrove-trash/a/photo (2).jpg")
                .exists()
        );

        // Restoring when a new file took the old name doesn't overwrite it.
        write(&fx, "a/photo.jpg", "three");
        let conn = fx.db.conn().unwrap();
        let item = get(&conn, second).unwrap();
        let restored = put_back(&fx, &item);
        assert_eq!(restored, fx.media.path().join("a/photo (2).jpg"));
        assert_eq!(
            std::fs::read_to_string(fx.media.path().join("a/photo.jpg")).unwrap(),
            "three"
        );
    }

    #[test]
    fn trash_goes_as_high_up_as_it_can() {
        let fx = fixture();
        write(&fx, "photos/trip/a.jpg", "x");
        let root = fx.media.path();
        assert_eq!(
            trash_locations(root, &root.join("photos/trip/a.jpg")),
            [
                root.join(".pixelgrove-trash/photos/trip/a.jpg"),
                root.join("photos/.pixelgrove-trash/trip/a.jpg"),
                root.join("photos/trip/.pixelgrove-trash/a.jpg"),
            ]
        );

        // The README's Docker setup: `/media` belongs to root, the libraries in it don't.
        if rustix::process::geteuid().is_root() {
            return; // Root may write anywhere.
        }
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o555)).unwrap();
        let id = trash(&fx, "photos/trip/a.jpg");
        let trashed = root.join("photos/.pixelgrove-trash/trip/a.jpg").exists();
        let item = get(&fx.db.conn().unwrap(), id.unwrap()).unwrap();
        let restored = put_back(&fx, &item);
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(trashed);
        assert_eq!(restored, root.join("photos/trip/a.jpg"));
    }

    #[test]
    fn moves_at_the_same_moment_get_different_names() {
        let fx = fixture();
        let target = fx.media.path().join("in/x.jpg");
        std::thread::scope(|scope| {
            for i in 0..8 {
                write(&fx, &format!("from{i}/x.jpg"), &i.to_string());
                let (from, target) = (fx.media.path().join(format!("from{i}/x.jpg")), &target);
                scope.spawn(move || move_file(&from, target).unwrap());
            }
        });
        let files = std::fs::read_dir(fx.media.path().join("in")).unwrap();
        assert_eq!(files.count(), 8, "none was overwritten");
    }

    #[test]
    fn missing_file_is_reported() {
        let fx = fixture();
        assert_eq!(trash(&fx, "nope.jpg"), Err(MoveError::Missing));
    }

    #[test]
    fn delete_forever_and_purge() {
        let fx = fixture();
        write(&fx, "old.jpg", "x");
        write(&fx, "new.jpg", "y");
        let old = trash(&fx, "old.jpg").unwrap();
        let new = trash(&fx, "new.jpg").unwrap();
        let conn = fx.db.conn().unwrap();
        conn.execute(
            "UPDATE trash SET deleted_at = ?1 WHERE id = ?2",
            params![crate::auth::now() - RETENTION.as_secs() as i64 - 1, old],
        )
        .unwrap();
        assert_eq!(purge_expired(&conn).unwrap(), 1);
        assert!(get(&conn, old).is_none());
        assert!(!fx.media.path().join(".pixelgrove-trash/old.jpg").exists());

        let item = get(&conn, new).unwrap();
        delete_forever(&conn, &item).unwrap().unwrap();
        assert!(!fx.media.path().join(".pixelgrove-trash/new.jpg").exists());
    }

    #[test]
    fn read_only_files_are_reported() {
        use std::os::unix::fs::PermissionsExt;
        let fx = fixture();
        write(&fx, "locked/photo.jpg", "x");
        let locked = fx.media.path().join("locked");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
        let result = trash(&fx, "locked/photo.jpg");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        // Root ignores permissions, so only check when running unprivileged.
        if !rustix::process::geteuid().is_root() {
            assert_eq!(result, Err(MoveError::ReadOnly));
        }
    }
}
