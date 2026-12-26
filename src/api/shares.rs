//! Managing share links (editors and admins). Editors see their own links; admins see
//! everyone's.

use std::path::Path;

use axum::Json;
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Deserializer, Serialize};

use rusqlite::params_from_iter;

use super::browse::{
    Cover, MEDIA_ITEM_COLUMNS, MediaItem, Paged, cover, not_hidden, not_in_hidden_folders,
    relative, subtree, summarize, visible_folder,
};
use super::{ApiError, ApiResult, CurrentUser};
use crate::auth::{Role, User};
use crate::server::AppState;
use crate::shares::{self, Changes, NewShare, Share};

const MAX_EXPIRY_DAYS: i64 = 3650;
/// The most items one picked-items link can hold.
const MAX_ITEMS: usize = 10_000;

#[derive(Serialize)]
pub struct ShareView {
    id: i64,
    token: String,
    /// Absolute when a public URL is configured, otherwise a path for the browser to
    /// complete with its own origin.
    url: String,
    kind: &'static str,
    /// Item or folder name (for picked items, what they are: "3 photos"), and its path
    /// relative to the media root ("" for picked items).
    name: String,
    path: String,
    cover: Option<Cover>,
    /// The folder's id, for linking to it in the library.
    folder_id: Option<i64>,
    media_id: Option<i64>,
    created_at: i64,
    created_by: String,
    expires_at: Option<i64>,
    has_password: bool,
    allow_download: bool,
    views: i64,
    last_viewed_at: Option<i64>,
}

pub fn share_url(state: &AppState, token: &str) -> String {
    let base = state
        .config
        .public_url
        .as_deref()
        .map(|u| u.trim_end_matches('/'))
        .unwrap_or("");
    format!("{base}/s/{token}")
}

fn view(conn: &Connection, state: &AppState, share: Share) -> anyhow::Result<ShareView> {
    let created_by: String = conn
        .query_row(
            "SELECT username FROM users WHERE id = ?1",
            [share.created_by],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or_default();
    let (kind, name, path, cover, folder_id) = if share.is_items() {
        let (name, cover) = items_summary(conn, &share)?;
        ("items", name, String::new(), cover, None)
    } else if let Some(media_id) = share.media_id {
        let row = conn
            .query_row(
                "SELECT m.name, f.path, r.path, m.id, m.kind, m.mtime, f.id FROM media m
                 JOIN folders f ON f.id = m.folder_id JOIN roots r ON r.id = f.root_id
                 WHERE m.id = ?1",
                [media_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        relative(&r.get::<_, String>(1)?, &r.get::<_, String>(2)?),
                        cover(r, 3)?,
                        r.get::<_, i64>(6)?,
                    ))
                },
            )
            .optional()?;
        let (name, folder, cover, folder_id) = row.unwrap_or_default();
        let path = if folder.is_empty() {
            name.clone()
        } else {
            format!("{folder}/{name}")
        };
        ("media", name, path, cover, Some(folder_id))
    } else {
        let folder_path = share.folder_path.clone().unwrap_or_default();
        // The cover visitors see: nothing hidden for the link.
        let hidden = crate::auth::Hidden::for_share(conn, Some(share.created_by))?;
        let (below, mut params) = subtree("f.path", &folder_path);
        let (visible, visible_params) = not_in_hidden_folders(&hidden, "f.path");
        params.extend(visible_params);
        let (_, _, cover) = summarize(conn, &format!("{below} AND {visible}"), &params, &hidden)?;
        let row: Option<(i64, String)> = conn
            .query_row(
                "SELECT f.id, r.path FROM folders f JOIN roots r ON r.id = f.root_id WHERE f.path = ?1",
                [&folder_path],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let name = Path::new(&folder_path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let path = row.as_ref().map_or_else(
            || folder_path.clone(),
            |(_, root)| relative(&folder_path, root),
        );
        ("folder", name, path, cover, row.map(|(id, _)| id))
    };
    Ok(ShareView {
        url: share_url(state, &share.token),
        id: share.id,
        token: share.token,
        kind,
        name,
        path,
        cover,
        folder_id,
        media_id: share.media_id,
        created_at: share.created_at,
        created_by,
        expires_at: share.expires_at,
        has_password: share.password_hash.is_some(),
        allow_download: share.allow_download,
        views: share.views,
        last_viewed_at: share.last_viewed_at,
    })
}

/// The query over a picked-items link's visible items (on `m` and `f`), with its
/// parameters. Items hidden since the link was made are left out.
fn items_from(hidden: &crate::auth::Hidden, share_id: i64) -> (String, Vec<String>) {
    let (folders, mut params) = not_in_hidden_folders(hidden, "f.path");
    params.insert(0, share_id.to_string());
    let visible = not_hidden(hidden, "m.id");
    (
        format!(
            "FROM share_items s JOIN media m ON m.id = s.media_id
             JOIN folders f ON f.id = m.folder_id
             WHERE s.share_id = CAST(? AS INTEGER) AND {folders} AND {visible}"
        ),
        params,
    )
}

/// What a picked-items link holds, as a name ("3 photos and 1 video"), and its cover
/// (the newest item).
pub(super) fn items_summary(
    conn: &Connection,
    share: &Share,
) -> anyhow::Result<(String, Option<Cover>)> {
    let hidden = crate::auth::Hidden::for_share(conn, Some(share.created_by))?;
    let (from, params) = items_from(&hidden, share.id);
    let (total, videos): (i64, i64) = conn.query_row(
        &format!("SELECT count(*), coalesce(sum(m.kind = 'video'), 0) {from}"),
        params_from_iter(&params),
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let cover = conn
        .query_row(
            &format!(
                "SELECT m.id, m.kind, m.mtime {from} ORDER BY m.taken_at DESC, m.id DESC LIMIT 1"
            ),
            params_from_iter(&params),
            |r| cover(r, 0),
        )
        .optional()?
        .flatten();
    Ok((items_name(total - videos, videos), cover))
}

fn items_name(photos: i64, videos: i64) -> String {
    let count = |n: i64, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
    match (photos, videos) {
        (0, 0) => "No items".into(),
        (p, 0) => count(p, "photo"),
        (0, v) => count(v, "video"),
        (p, v) => format!("{} and {}", count(p, "photo"), count(v, "video")),
    }
}

/// A page of a picked-items link's visible items, newest first.
pub(super) fn items_page(
    conn: &Connection,
    share: &Share,
    offset: i64,
    limit: i64,
) -> anyhow::Result<Paged<MediaItem>> {
    let hidden = crate::auth::Hidden::for_share(conn, Some(share.created_by))?;
    let (from, mut params) = items_from(&hidden, share.id);
    let total = conn.query_row(
        &format!("SELECT count(*) {from}"),
        params_from_iter(&params),
        |r| r.get(0),
    )?;
    params.push(limit.to_string());
    params.push(offset.to_string());
    let items = conn
        .prepare(&format!(
            "SELECT {MEDIA_ITEM_COLUMNS} {from}
             ORDER BY m.taken_at DESC, m.id DESC
             LIMIT CAST(? AS INTEGER) OFFSET CAST(? AS INTEGER)"
        ))?
        .query_map(params_from_iter(&params), MediaItem::from_row)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Paged { items, total })
}

pub async fn list(
    State(state): State<AppState>,
    current: CurrentUser,
) -> ApiResult<Json<Vec<ShareView>>> {
    current.require(Role::Editor)?;
    let owner = (current.user.role != Role::Admin).then_some(current.user.id);
    let state2 = state.clone();
    let views = state
        .db
        .run(move |conn| {
            shares::list(conn, owner)?
                .into_iter()
                .map(|share| view(conn, &state2, share))
                .collect::<anyhow::Result<Vec<_>>>()
        })
        .await?;
    Ok(Json(views))
}

#[derive(Deserialize)]
pub struct CreateShare {
    media_id: Option<i64>,
    folder_id: Option<i64>,
    /// Several picked photos and videos, shared as one link.
    #[serde(default)]
    media_ids: Vec<i64>,
    /// Days until the link stops working; omitted or null for never.
    expires_in_days: Option<i64>,
    password: Option<String>,
    #[serde(default = "yes")]
    allow_download: bool,
}

fn yes() -> bool {
    true
}

fn expiry(days: Option<i64>) -> ApiResult<Option<i64>> {
    match days {
        None => Ok(None),
        Some(days) if (1..=MAX_EXPIRY_DAYS).contains(&days) => {
            Ok(Some(crate::auth::now() + days * 86_400))
        }
        Some(_) => Err(ApiError::bad_request(
            "Choose an expiry between 1 and 3650 days.",
        )),
    }
}

fn clean_password(password: Option<String>) -> ApiResult<Option<String>> {
    match password.filter(|p| !p.is_empty()) {
        Some(p) if p.chars().count() < 4 => Err(ApiError::bad_request(
            "Use a password of at least 4 characters.",
        )),
        other => Ok(other),
    }
}

pub async fn create(
    State(state): State<AppState>,
    current: CurrentUser,
    Json(body): Json<CreateShare>,
) -> ApiResult<(StatusCode, Json<ShareView>)> {
    current.require(Role::Editor)?;
    let expires_at = expiry(body.expires_in_days)?;
    let password = clean_password(body.password)?;
    let user = current.user;
    let state2 = state.clone();
    let view = state
        .db
        .run(move |conn| {
            Ok(create_share(
                conn,
                &state2,
                &user,
                body.media_id,
                body.folder_id,
                body.media_ids,
                expires_at,
                password.as_deref(),
                body.allow_download,
            ))
        })
        .await??;
    Ok((StatusCode::CREATED, Json(view)))
}

#[allow(clippy::too_many_arguments)]
fn create_share(
    conn: &Connection,
    state: &AppState,
    user: &User,
    media_id: Option<i64>,
    folder_id: Option<i64>,
    mut media_ids: Vec<i64>,
    expires_at: Option<i64>,
    password: Option<&str>,
    allow_download: bool,
) -> ApiResult<ShareView> {
    let not_found = || ApiError::status(StatusCode::NOT_FOUND, "Not found.");
    // The answer names the item, so it must be one they can see.
    let check_visible = |id: i64| {
        let media = super::media::load(conn, id)?.ok_or_else(not_found)?;
        if !user.can_access(Path::new(&media.folder_path))
            || user.hidden.hides_media(conn, id, &media.folder_path)?
        {
            return Err(not_found());
        }
        Ok(())
    };
    media_ids.sort_unstable();
    media_ids.dedup();
    if media_ids.len() > MAX_ITEMS {
        return Err(ApiError::bad_request(
            "Share at most 10,000 items in one link.",
        ));
    }
    // One picked item is an ordinary single-item link.
    let media_id = match (media_id, media_ids.as_slice()) {
        (None, [only]) => {
            let only = *only;
            media_ids.clear();
            Some(only)
        }
        _ => media_id,
    };
    let (media_id, folder_path) = match (media_id, folder_id) {
        (None, None) if !media_ids.is_empty() => {
            for &id in &media_ids {
                check_visible(id)?;
            }
            (None, None)
        }
        (Some(id), None) if media_ids.is_empty() => {
            check_visible(id)?;
            (Some(id), None)
        }
        (None, Some(id)) if media_ids.is_empty() => {
            (None, Some(visible_folder(conn, user, id)?.path))
        }
        _ => {
            return Err(ApiError::bad_request(
                "Share one item, some picked items, or one folder.",
            ));
        }
    };
    let share = shares::create(
        conn,
        &NewShare {
            media_id,
            folder_path: folder_path.as_deref(),
            media_ids: &media_ids,
            created_by: user.id,
            expires_at,
            password,
            allow_download,
        },
    )?;
    Ok(view(conn, state, share)?)
}

/// Distinguishes a missing field (leave as is) from `null` (clear it).
fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<Option<T>>, D::Error> {
    Ok(Some(Option::deserialize(d)?))
}

#[derive(Deserialize)]
pub struct UpdateShare {
    #[serde(default, deserialize_with = "present")]
    expires_in_days: Option<Option<i64>>,
    /// A new password, or null / "" to remove it.
    #[serde(default, deserialize_with = "present")]
    password: Option<Option<String>>,
    allow_download: Option<bool>,
}

async fn owned_share(state: &AppState, user: &User, id: i64) -> ApiResult<Share> {
    let share = state
        .db
        .run(move |conn| shares::get(conn, id))
        .await?
        .ok_or_else(|| ApiError::status(StatusCode::NOT_FOUND, "No such link."))?;
    if share.created_by != user.id && user.role != Role::Admin {
        return Err(ApiError::status(StatusCode::NOT_FOUND, "No such link."));
    }
    Ok(share)
}

pub async fn update(
    State(state): State<AppState>,
    current: CurrentUser,
    UrlPath(id): UrlPath<i64>,
    Json(body): Json<UpdateShare>,
) -> ApiResult<Json<ShareView>> {
    current.require(Role::Editor)?;
    owned_share(&state, &current.user, id).await?;
    let expires_at = body.expires_in_days.map(expiry).transpose()?;
    let password = body.password.map(clean_password).transpose()?;
    let state2 = state.clone();
    let view = state
        .db
        .run(move |conn| {
            shares::update(
                conn,
                id,
                &Changes {
                    expires_at,
                    password: password.as_ref().map(|p| p.as_deref()),
                    allow_download: body.allow_download,
                },
            )?;
            let share = shares::get(conn, id)?.expect("exists");
            view(conn, &state2, share)
        })
        .await?;
    Ok(Json(view))
}

pub async fn delete(
    State(state): State<AppState>,
    current: CurrentUser,
    UrlPath(id): UrlPath<i64>,
) -> ApiResult<StatusCode> {
    current.require(Role::Editor)?;
    owned_share(&state, &current.user, id).await?;
    state.db.run(move |conn| shares::delete(conn, id)).await?;
    Ok(StatusCode::NO_CONTENT)
}
