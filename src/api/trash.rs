//! Moving media to the trash (or deleting it outright), and the Trash page (restore,
//! delete forever, empty).

use std::path::{Path, PathBuf};

use axum::Json;
use axum::extract::{Path as UrlPath, Query, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde::Serialize;

use super::browse::{Page, Paged};
use super::media::{FileRef, Versioned, file_response, preview_response, visible};
use super::organize::{BatchResult, Failure, Selection};
use super::{ApiError, ApiResult, CurrentUser};
use crate::auth::{Role, User};
use crate::scanner;
use crate::server::AppState;
use crate::trash::{self, MoveError, RETENTION, TrashItem, Trashed};

fn move_error(err: MoveError) -> ApiError {
    match err {
        MoveError::ReadOnly => ApiError::status(
            StatusCode::CONFLICT,
            "This folder is read-only, so PixelGrove can't change files in it. Mount it read-write to use Trash and Delete.",
        ),
        MoveError::Missing => {
            ApiError::status(StatusCode::NOT_FOUND, "The file is no longer on disk.")
        }
    }
}

/// Moves an item to the trash.
pub async fn trash_media(
    State(state): State<AppState>,
    current: CurrentUser,
    UrlPath(id): UrlPath<i64>,
) -> ApiResult<StatusCode> {
    current.require(Role::Editor)?;
    first(remove(&state, &current.user, vec![id], Removal::Trash).await?)
}

/// Moves a selection to the trash.
pub async fn trash_many(
    State(state): State<AppState>,
    current: CurrentUser,
    Json(selection): Json<Selection>,
) -> ApiResult<Json<BatchResult>> {
    current.require(Role::Editor)?;
    let ids = selection.checked()?;
    let results = remove(&state, &current.user, ids.clone(), Removal::Trash).await?;
    Ok(Json(batch_result(ids, results)))
}

/// Deletes an item for good, without the trash.
pub async fn delete_media(
    State(state): State<AppState>,
    current: CurrentUser,
    UrlPath(id): UrlPath<i64>,
) -> ApiResult<StatusCode> {
    current.require(Role::Editor)?;
    first(remove(&state, &current.user, vec![id], Removal::Delete).await?)
}

/// Deletes a selection for good, without the trash.
pub async fn delete_many(
    State(state): State<AppState>,
    current: CurrentUser,
    Json(selection): Json<Selection>,
) -> ApiResult<Json<BatchResult>> {
    current.require(Role::Editor)?;
    let ids = selection.checked()?;
    let results = remove(&state, &current.user, ids.clone(), Removal::Delete).await?;
    Ok(Json(batch_result(ids, results)))
}

fn first(mut results: Vec<ApiResult<()>>) -> ApiResult<StatusCode> {
    results
        .pop()
        .unwrap_or(Ok(()))
        .map(|()| StatusCode::NO_CONTENT)
}

fn batch_result(ids: Vec<i64>, results: Vec<ApiResult<()>>) -> BatchResult {
    let mut out = BatchResult::default();
    for (id, result) in ids.into_iter().zip(results) {
        match result {
            Ok(()) => out.done += 1,
            Err(err) => out.failed.push(Failure {
                id,
                error: err.message(),
            }),
        }
    }
    out
}

#[derive(Clone, Copy, PartialEq)]
enum Removal {
    Trash,
    Delete,
}

/// Trashes or deletes each item; one result per id, in order. The folders they were
/// in are rescanned once at the end.
async fn remove(
    state: &AppState,
    user: &User,
    ids: Vec<i64>,
    how: Removal,
) -> ApiResult<Vec<ApiResult<()>>> {
    let roots = state.indexer.roots();
    let mut results = Vec::with_capacity(ids.len());
    let mut gone = Vec::new();
    let mut gone_ids = Vec::new();
    for id in ids {
        let m = match visible(state, user.clone(), id).await {
            Ok(m) => m,
            Err(err) => {
                results.push(Err(err));
                continue;
            }
        };
        let original = m.path();
        let Some((root_id, root)) = roots
            .iter()
            .find(|(_, root)| original.starts_with(root))
            .cloned()
        else {
            results.push(Err(ApiError::status(StatusCode::NOT_FOUND, "Not found.")));
            continue;
        };
        let path = original.clone();
        let user_id = user.id;
        let result = match how {
            Removal::Trash => state
                .db
                .run(move |conn| {
                    trash::move_to_trash(
                        conn,
                        &Trashed {
                            media_id: m.id,
                            root_id,
                            root: &root,
                            original: &path,
                            name: &m.name,
                            kind: &m.kind,
                            size: m.size,
                            mtime: m.mtime,
                            taken_at: m.taken_at,
                            width: m.width,
                            height: m.height,
                            orientation: m.orientation,
                            duration_ms: m.duration_ms,
                            deleted_by: user_id,
                        },
                    )
                })
                .await?
                .map(|_| ()),
            Removal::Delete => {
                tokio::task::spawn_blocking(move || trash::delete_file(&path)).await??
            }
        };
        match result {
            Ok(()) => {
                gone.push(original);
                gone_ids.push(id);
                results.push(Ok(()));
            }
            Err(err) => results.push(Err(move_error(err))),
        }
    }
    // Drop them from the index now rather than waiting for the watcher.
    if !gone_ids.is_empty() {
        state
            .db
            .run(move |conn| scanner::forget(conn, &gone_ids))
            .await?;
        state.indexer.changed();
    }
    state.indexer.rescan(gone).await;
    Ok(results)
}

#[derive(Serialize)]
pub struct TrashEntry {
    id: i64,
    name: String,
    kind: String,
    /// Where it will be restored to, relative to its media root.
    original: String,
    width: Option<u32>,
    height: Option<u32>,
    taken_at: i64,
    duration_ms: Option<i64>,
    size: i64,
    deleted_at: i64,
    /// When it will be deleted for good.
    expires_at: i64,
    v: i64,
}

impl TrashEntry {
    fn new(item: TrashItem, roots: &[(i64, PathBuf)]) -> Self {
        let original = roots
            .iter()
            .find_map(|(_, root)| Path::new(&item.original_path).strip_prefix(root).ok())
            .map_or_else(
                || item.original_path.clone(),
                |p| p.to_string_lossy().into_owned(),
            );
        let (width, height) = if item.orientation.is_some_and(|o| o >= 5) {
            (item.height, item.width)
        } else {
            (item.width, item.height)
        };
        Self {
            id: item.id,
            name: item.name,
            kind: item.kind,
            original,
            width,
            height,
            taken_at: item.taken_at,
            duration_ms: item.duration_ms,
            size: item.size,
            deleted_at: item.deleted_at,
            expires_at: item.deleted_at + RETENTION.as_secs() as i64,
            v: item.mtime,
        }
    }
}

/// The trashed items the user may see (or just the one with `id`), most recently deleted
/// first: like in the library, not those outside their folders or hidden from them.
/// (Trash holds few items, so filtering by folder in Rust is fine.)
async fn visible_items(
    state: &AppState,
    user: &User,
    id: Option<i64>,
) -> ApiResult<Vec<TrashItem>> {
    let user = user.clone();
    let items = state
        .db
        .run(move |conn| {
            let mut items = trash::list(conn, user.hidden.rule.as_deref(), id)?;
            items.retain(|item| {
                let folder = Path::new(&item.original_path)
                    .parent()
                    .unwrap_or(Path::new("/"));
                user.can_access(folder) && !user.hidden.hides_folder(&folder.to_string_lossy())
            });
            Ok(items)
        })
        .await?;
    Ok(items)
}

async fn visible_item(state: &AppState, user: &User, id: i64) -> ApiResult<TrashItem> {
    visible_items(state, user, Some(id))
        .await?
        .pop()
        .ok_or_else(|| ApiError::status(StatusCode::NOT_FOUND, "Not in the trash."))
}

pub async fn list(
    State(state): State<AppState>,
    current: CurrentUser,
    Query(page): Query<Page>,
) -> ApiResult<Json<Paged<TrashEntry>>> {
    current.require(Role::Editor)?;
    let (offset, limit) = page.clamped();
    let items = visible_items(&state, &current.user, None).await?;
    let total = items.len() as i64;
    let roots = state.indexer.roots();
    let items = items
        .into_iter()
        .skip(offset as usize)
        .take(limit as usize)
        .map(|item| TrashEntry::new(item, &roots))
        .collect();
    Ok(Json(Paged { items, total }))
}

fn file_ref(item: &TrashItem) -> FileRef<'_> {
    FileRef {
        // Negative, so cached previews never collide with library media ids.
        cache_id: -item.id,
        path: Path::new(&item.trash_path),
        name: &item.name,
        kind: &item.kind,
        mtime: item.mtime,
        size: item.size,
        orientation: item.orientation,
        duration_ms: item.duration_ms,
        strip_location: false,
    }
}

pub async fn preview(
    State(state): State<AppState>,
    current: CurrentUser,
    UrlPath((id, variant)): UrlPath<(i64, String)>,
    Query(versioned): Query<Versioned>,
    request: Request,
) -> ApiResult<Response> {
    current.require(Role::Editor)?;
    let item = visible_item(&state, &current.user, id).await?;
    preview_response(&state, file_ref(&item), &variant, &versioned, request).await
}

pub async fn file(
    State(state): State<AppState>,
    current: CurrentUser,
    UrlPath(id): UrlPath<i64>,
    Query(versioned): Query<Versioned>,
    request: Request,
) -> ApiResult<Response> {
    current.require(Role::Editor)?;
    let item = visible_item(&state, &current.user, id).await?;
    file_response(&state, file_ref(&item), &versioned, request).await
}

pub async fn restore(
    State(state): State<AppState>,
    current: CurrentUser,
    UrlPath(id): UrlPath<i64>,
) -> ApiResult<StatusCode> {
    current.require(Role::Editor)?;
    let item = visible_item(&state, &current.user, id).await?;
    let (_, root) = state
        .indexer
        .root_of(Path::new(&item.original_path))
        .ok_or_else(|| ApiError::status(StatusCode::NOT_FOUND, "Not in the trash."))?;
    let db = state.db.clone();
    let restored = state
        .indexer
        .between_scans(move |excludes| trash::restore(&mut *db.conn()?, &item, &root, excludes))
        .await?
        .map_err(move_error)?;
    state.indexer.rescan(vec![restored]).await;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn delete_forever(
    State(state): State<AppState>,
    current: CurrentUser,
    UrlPath(id): UrlPath<i64>,
) -> ApiResult<StatusCode> {
    current.require(Role::Editor)?;
    let item = visible_item(&state, &current.user, id).await?;
    state
        .db
        .run(move |conn| trash::delete_forever(conn, &item))
        .await?
        .map_err(move_error)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Deletes everything in the trash that this user can see.
pub async fn empty(State(state): State<AppState>, current: CurrentUser) -> ApiResult<StatusCode> {
    current.require(Role::Editor)?;
    let items = visible_items(&state, &current.user, None).await?;
    state
        .db
        .run(move |conn| {
            for item in &items {
                if let Err(err) = trash::delete_forever(conn, item)? {
                    tracing::warn!(path = %item.trash_path, ?err, "couldn't delete trashed file");
                }
            }
            Ok(())
        })
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;

    use crate::api::test_support::TestApp;
    use crate::testdata;

    #[tokio::test]
    async fn trash_respects_hidden_items_and_gives_marks_back() {
        let app = TestApp::new();
        for name in ["open/a.jpg", "open/b.jpg", "secret/c.jpg"] {
            app.write_media(name, &testdata::jpeg_taken_at("2024:01:01 10:00:00"));
        }
        app.scan();
        let admin = app.setup_admin().await;
        let editor = app.user_session(&admin, "ed", "editor").await;
        let [a, b, c] = ["a.jpg", "b.jpg", "c.jpg"].map(|n| app.media_id(n));
        for uri in [
            format!("/api/media/{a}/favorite"),
            format!("/api/media/{b}/favorite"),
        ] {
            app.send("PUT", &uri, None, Some(&editor)).await;
        }
        let ids = serde_json::json!({"ids": [a, b, c]});
        let show = |on: bool| {
            app.send(
                "PUT",
                "/api/auth/show-hidden",
                Some(serde_json::json!({"show": on})),
                Some(&admin),
            )
        };
        // A hidden photo and one in a hidden folder.
        for uri in [
            format!("/api/media/{a}/hidden"),
            format!("/api/folders/{}/hidden", app.folder_id("secret")),
        ] {
            let hidden = app.send("PUT", &uri, None, Some(&admin)).await;
            assert!(hidden.status.is_success(), "{uri}: {:?}", hidden.body);
        }
        assert!(show(true).await.status.is_success());
        let trashed = app
            .send("POST", "/api/media/trash", Some(ids), Some(&admin))
            .await;
        assert_eq!(trashed.body["done"], 3, "{:?}", trashed.body);

        // The admin (showing hidden items) sees all three, the editor only the open one.
        let list = app.send("GET", "/api/trash", None, Some(&admin)).await;
        assert_eq!(list.body["total"], 3);
        let id_of = |name: &str| {
            let items = list.body["items"].as_array().unwrap();
            let item = items.iter().find(|i| i["name"] == name).unwrap();
            item["id"].as_i64().unwrap()
        };
        let theirs = app.send("GET", "/api/trash", None, Some(&editor)).await;
        assert_eq!(theirs.body["total"], 1, "{:?}", theirs.body);
        assert_eq!(theirs.body["items"][0]["name"], "b.jpg");
        for name in ["a.jpg", "c.jpg"] {
            let id = id_of(name);
            let file = app
                .get_raw(&format!("/api/trash/{id}/file"), &editor, None)
                .await;
            assert_eq!(file.status(), StatusCode::NOT_FOUND, "{name}");
            for (method, uri) in [
                ("POST", format!("/api/trash/{id}/restore")),
                ("DELETE", format!("/api/trash/{id}")),
            ] {
                let refused = app.send(method, &uri, None, Some(&editor)).await;
                assert_eq!(refused.status, StatusCode::NOT_FOUND, "{method} {name}");
            }
        }
        assert!(show(false).await.status.is_success());
        let list = app.send("GET", "/api/trash", None, Some(&admin)).await;
        assert_eq!(list.body["total"], 1, "hidden items are off");
        assert!(show(true).await.status.is_success());

        // Emptying the trash is only about what one sees.
        app.send("DELETE", "/api/trash", None, Some(&editor)).await;
        for id in [id_of("a.jpg"), id_of("c.jpg")] {
            let restored = app
                .send(
                    "POST",
                    &format!("/api/trash/{id}/restore"),
                    None,
                    Some(&admin),
                )
                .await;
            assert_eq!(
                restored.status,
                StatusCode::NO_CONTENT,
                "{:?}",
                restored.body
            );
        }

        // Back with their marks: hidden from the editor, whose favorite is remembered.
        let timeline = app.send("GET", "/api/timeline", None, Some(&editor)).await;
        assert_eq!(timeline.body["items"].as_array().unwrap().len(), 0);
        let a = app.media_id("a.jpg");
        let detail = app
            .send("GET", &format!("/api/media/{a}"), None, Some(&admin))
            .await;
        assert_eq!(detail.body["hidden"], "photo");
        assert!(detail.body["size"].as_i64().unwrap() > 0, "scanned again");
        app.send(
            "DELETE",
            &format!("/api/media/{a}/hidden"),
            None,
            Some(&admin),
        )
        .await;
        let favorites = app.send("GET", "/api/favorites", None, Some(&editor)).await;
        assert_eq!(favorites.body["total"], 1);
    }

    #[tokio::test]
    async fn the_last_photo_can_go_too() {
        for how in ["trash", "delete"] {
            let app = TestApp::new();
            app.write_media("a.jpg", &testdata::jpeg_taken_at("2024:01:01 10:00:00"));
            app.scan();
            let admin = app.setup_admin().await;
            let ids = serde_json::json!({"ids": [app.media_id("a.jpg")]});
            let gone = app
                .send(
                    "POST",
                    &format!("/api/media/{how}"),
                    Some(ids),
                    Some(&admin),
                )
                .await;
            assert_eq!(gone.body["done"], 1);
            let timeline = app.send("GET", "/api/timeline", None, Some(&admin)).await;
            assert_eq!(
                timeline.body["items"].as_array().unwrap().len(),
                0,
                "an empty media folder isn't always an unmounted one"
            );
        }
    }

    #[tokio::test]
    async fn trash_restore_and_delete() {
        let app = TestApp::new();
        app.write_media(
            "trip/a.jpg",
            &testdata::jpeg_taken_at("2024:01:01 10:00:00"),
        );
        app.write_media(
            "trip/b.jpg",
            &testdata::jpeg_taken_at("2024:01:02 10:00:00"),
        );
        app.scan();
        let admin = app.setup_admin().await;
        let editor = app.user_session(&admin, "ed", "editor").await;
        let viewer = app.user_session(&admin, "vi", "viewer").await;
        let a = app.media_id("a.jpg");

        let refused = app
            .send(
                "POST",
                &format!("/api/media/{a}/trash"),
                None,
                Some(&viewer),
            )
            .await;
        assert_eq!(refused.status, StatusCode::FORBIDDEN);

        let trashed = app
            .send(
                "POST",
                &format!("/api/media/{a}/trash"),
                None,
                Some(&editor),
            )
            .await;
        assert_eq!(trashed.status, StatusCode::NO_CONTENT, "{:?}", trashed.body);
        assert!(!app.media_root().join("trip/a.jpg").exists());
        assert!(
            app.media_root()
                .join(".pixelgrove-trash/trip/a.jpg")
                .exists()
        );
        // Gone from the library right away.
        let trip = app.folder_id("trip");
        let media = app
            .send(
                "GET",
                &format!("/api/folders/{trip}/media"),
                None,
                Some(&editor),
            )
            .await;
        assert_eq!(media.body["total"], 1);

        let list = app.send("GET", "/api/trash", None, Some(&editor)).await;
        assert_eq!(list.body["total"], 1);
        let entry = &list.body["items"][0];
        assert_eq!(entry["original"], "trip/a.jpg");
        let id = entry["id"].as_i64().unwrap();
        let preview = app
            .get_raw(&format!("/api/trash/{id}/preview/thumb"), &editor, None)
            .await;
        assert_eq!(preview.status(), StatusCode::OK);

        let restored = app
            .send(
                "POST",
                &format!("/api/trash/{id}/restore"),
                None,
                Some(&editor),
            )
            .await;
        assert_eq!(restored.status, StatusCode::NO_CONTENT);
        assert!(app.media_root().join("trip/a.jpg").exists());
        let media = app
            .send(
                "GET",
                &format!("/api/folders/{trip}/media"),
                None,
                Some(&editor),
            )
            .await;
        assert_eq!(media.body["total"], 2, "restored items are indexed again");

        // Trash again, then delete for good.
        let a = app.media_id("a.jpg");
        app.send(
            "POST",
            &format!("/api/media/{a}/trash"),
            None,
            Some(&editor),
        )
        .await;
        let list = app.send("GET", "/api/trash", None, Some(&editor)).await;
        let id = list.body["items"][0]["id"].as_i64().unwrap();
        let deleted = app
            .send("DELETE", &format!("/api/trash/{id}"), None, Some(&editor))
            .await;
        assert_eq!(deleted.status, StatusCode::NO_CONTENT);
        assert!(
            !app.media_root()
                .join(".pixelgrove-trash/trip/a.jpg")
                .exists()
        );
        assert_eq!(
            app.send("GET", "/api/trash", None, Some(&editor))
                .await
                .body["total"],
            0
        );
    }

    #[tokio::test]
    async fn empty_trash() {
        let app = TestApp::new();
        app.write_media("x/1.jpg", &testdata::jpeg_with_exif());
        app.write_media("x/2.jpg", &testdata::jpeg_with_exif());
        app.scan();
        let admin = app.setup_admin().await;
        for name in ["1.jpg", "2.jpg"] {
            let id = app.media_id(name);
            app.send(
                "POST",
                &format!("/api/media/{id}/trash"),
                None,
                Some(&admin),
            )
            .await;
        }
        assert_eq!(
            app.send("GET", "/api/trash", None, Some(&admin)).await.body["total"],
            2
        );
        let emptied = app.send("DELETE", "/api/trash", None, Some(&admin)).await;
        assert_eq!(emptied.status, StatusCode::NO_CONTENT);
        assert_eq!(
            app.send("GET", "/api/trash", None, Some(&admin)).await.body["total"],
            0
        );
    }
}
