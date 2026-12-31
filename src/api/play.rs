//! Temporary links for external video players. A player is another program, so it
//! doesn't send the browser's session cookie; the link carries a random key instead.
//!
//! A key stands for one video and one sign-in session, and every request checks both
//! again: signing out, disabling the user, hiding the video or limiting the user's
//! folders stops the link. Keys are kept in memory, so a restart drops them too.

use std::collections::HashMap;
use std::sync::Mutex;

use axum::Json;
use axum::extract::{Path as UrlPath, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use serde::Serialize;

use super::media::{percent_encode, serve_file, visible};
use super::{ApiError, ApiResult, CurrentUser};
use crate::server::AppState;

/// How long a link works: long enough to pause a film and come back to it.
const LIFETIME_SECS: i64 = 24 * 3600;

struct Link {
    session: String,
    media_id: i64,
    expires_at: i64,
}

#[derive(Default)]
pub struct PlayLinks(Mutex<HashMap<String, Link>>);

impl PlayLinks {
    /// The key for this session and video: the one it already has, or a new one.
    fn key(&self, session: &str, media_id: i64, now: i64) -> anyhow::Result<String> {
        let mut links = self.0.lock().unwrap_or_else(|e| e.into_inner());
        links.retain(|_, link| link.expires_at > now);
        let expires_at = now + LIFETIME_SECS;
        if let Some((key, link)) = links
            .iter_mut()
            .find(|(_, l)| l.media_id == media_id && l.session == session)
        {
            link.expires_at = expires_at;
            return Ok(key.clone());
        }
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("getrandom: {e}"))?;
        let key = hex::encode(bytes);
        links.insert(
            key.clone(),
            Link {
                session: session.to_string(),
                media_id,
                expires_at,
            },
        );
        Ok(key)
    }

    fn get(&self, key: &str, now: i64) -> Option<(String, i64)> {
        let links = self.0.lock().unwrap_or_else(|e| e.into_inner());
        links
            .get(key)
            .filter(|link| link.expires_at > now)
            .map(|link| (link.session.clone(), link.media_id))
    }
}

#[derive(Serialize)]
pub struct PlayLink {
    /// Path on this server, ending in the file name (players show it, and go by its
    /// extension).
    path: String,
}

pub async fn create(
    State(state): State<AppState>,
    current: CurrentUser,
    UrlPath(id): UrlPath<i64>,
) -> ApiResult<Json<PlayLink>> {
    let m = visible(&state, current.user, id).await?;
    if m.kind != "video" {
        return Err(ApiError::bad_request("Only videos open in a player."));
    }
    let key = state
        .play_links
        .key(&current.token, m.id, crate::auth::now())?;
    Ok(Json(PlayLink {
        path: format!("/api/play/{key}/{}", percent_encode(&m.name)),
    }))
}

/// The original file (never remuxed: players read every container), with range support.
pub async fn file(
    State(state): State<AppState>,
    UrlPath((key, _name)): UrlPath<(String, String)>,
    request: Request,
) -> ApiResult<Response> {
    let gone = || ApiError::status(StatusCode::NOT_FOUND, "This link has expired.");
    let (session, id) = state
        .play_links
        .get(&key, crate::auth::now())
        .ok_or_else(gone)?;
    let user = state
        .db
        .run(move |conn| crate::auth::session_user(conn, &session))
        .await?
        .ok_or_else(gone)?;
    let m = visible(&state, user, id).await?;
    let mut response = serve_file(&m.path(), request).await?;
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-cache"),
    );
    Ok(response)
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;

    use super::{LIFETIME_SECS, PlayLinks};
    use crate::api::test_support::TestApp;
    use crate::testdata;

    #[test]
    fn keys_are_reused_and_expire() {
        let links = PlayLinks::default();
        let key = links.key("a", 1, 0).unwrap();
        assert_eq!(links.key("a", 1, 10).unwrap(), key);
        assert_ne!(links.key("b", 1, 10).unwrap(), key);
        assert!(links.get(&key, LIFETIME_SECS).is_some());
        assert!(links.get(&key, LIFETIME_SECS + 10).is_none());
    }

    #[tokio::test]
    async fn plays_without_a_cookie_until_sign_out() {
        let app = TestApp::new();
        let clip = include_bytes!("../../tests/fixtures/clip.mkv");
        app.write_media("films/my clip #1.mkv", clip);
        app.write_media("films/a.jpg", &testdata::jpeg_with_exif());
        app.scan();
        let admin = app.setup_admin().await;
        let id = app.media_id("my clip #1.mkv");

        let photo = app.media_id("a.jpg");
        let refused = app
            .send(
                "POST",
                &format!("/api/media/{photo}/play-link"),
                None,
                Some(&admin),
            )
            .await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST);

        let link = app
            .send(
                "POST",
                &format!("/api/media/{id}/play-link"),
                None,
                Some(&admin),
            )
            .await;
        let path = link.body["path"].as_str().unwrap().to_string();
        assert!(path.ends_with("/my%20clip%20%231.mkv"), "{path}");

        let whole = app.get_raw(&path, "", None).await;
        assert_eq!(whole.status(), StatusCode::OK);
        assert_eq!(whole.headers()["content-length"], clip.len().to_string());
        let part = app.get_raw(&path, "", Some("bytes=0-3")).await;
        assert_eq!(part.status(), StatusCode::PARTIAL_CONTENT);

        app.send("POST", "/api/auth/logout", None, Some(&admin))
            .await;
        let after = app.get_raw(&path, "", None).await;
        assert_eq!(after.status(), StatusCode::NOT_FOUND);
    }
}
