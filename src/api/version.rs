//! About: which build this is, for signed-in users, and the update check, for admins.

use axum::Json;
use axum::extract::State;
use serde::{Deserialize, Serialize};

use super::{AdminUser, ApiResult, CurrentUser};
use crate::auth::Role;
use crate::server::AppState;
use crate::updates::{self, Updates};
use crate::version;

#[derive(Serialize)]
pub struct About {
    /// "Version 0.1.0 · Build 68 · Dev".
    line: String,
    /// Admins only.
    updates: Option<Updates>,
}

pub async fn about(State(state): State<AppState>, current: CurrentUser) -> ApiResult<Json<About>> {
    let updates = if current.user.role >= Role::Admin {
        Some(state.db.run(|conn| updates::status(conn)).await?)
    } else {
        None
    };
    Ok(Json(About {
        line: version::line(),
        updates,
    }))
}

#[derive(Deserialize)]
pub struct Change {
    check: Option<bool>,
    dev: Option<bool>,
    #[serde(default)]
    dismiss: bool,
}

pub async fn change_updates(
    State(state): State<AppState>,
    _: AdminUser,
    Json(change): Json<Change>,
) -> ApiResult<Json<Updates>> {
    let ask = change.check == Some(true) || change.dev.is_some();
    let shown = state
        .db
        .run(move |conn| updates::change(conn, change.check, change.dev, change.dismiss))
        .await?;
    if ask {
        let db = state.db.clone();
        tokio::spawn(async move { updates::check_if_due(&db).await });
    }
    Ok(Json(shown))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::json;

    use crate::api::test_support::TestApp;

    #[tokio::test]
    async fn only_admins_see_and_change_the_update_check() {
        let app = TestApp::new();
        let admin = app.setup_admin().await;
        let viewer = app.user_session(&admin, "viewer", "viewer").await;

        let anonymous = app.send("GET", "/api/about", None, None).await;
        assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);
        let about = app.send("GET", "/api/about", None, Some(&viewer)).await;
        assert!(about.body["line"].as_str().unwrap().starts_with("Version "));
        assert!(about.body["updates"].is_null());
        let about = app.send("GET", "/api/about", None, Some(&admin)).await;
        assert!(about.body["updates"]["check"].is_boolean());

        let off = Some(json!({"check": false}));
        let refused = app
            .send("PUT", "/api/settings/updates", off.clone(), Some(&viewer))
            .await;
        assert_eq!(refused.status, StatusCode::FORBIDDEN);
        let changed = app
            .send("PUT", "/api/settings/updates", off, Some(&admin))
            .await;
        assert_eq!(changed.body["check"], false);
    }
}
