//! The update check: at most once a day, `build.json` is read from the chosen channel's GitHub
//! release, and admins see a notice that links to the release page. Nothing about the library or
//! its users is sent, and nothing is downloaded or installed. The choices and the last answer are
//! one row of the database's `settings` table.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::db::Db;
use crate::version;

const KEY: &str = "updates";
const REPO: &str = "https://github.com/singularity098/pixelgrove";
const DAY: u64 = 24 * 60 * 60;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct State {
    /// On or off, once picked; until then on, except in a local build.
    check: Option<bool>,
    /// "release" or "dev"; empty follows the build's own.
    channel: String,
    /// The build whose notice was closed: it and older ones stay hidden.
    dismissed: u32,
    /// When each channel was last asked, and what it said.
    release: Checked,
    dev: Checked,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Checked {
    at: u64,
    version: String,
    build: u32,
}

impl State {
    fn enabled(&self) -> bool {
        self.check.unwrap_or(version::channel() != "local")
    }

    fn dev(&self) -> bool {
        self.channel == "dev" || (self.channel.is_empty() && version::channel() == "dev")
    }

    fn checked(&mut self) -> &mut Checked {
        if self.dev() {
            &mut self.dev
        } else {
            &mut self.release
        }
    }
}

/// What the web UI shows admins.
#[derive(Debug, Serialize)]
pub struct Updates {
    pub check: bool,
    pub dev: bool,
    /// The newer build, when there's one that hasn't been dismissed.
    pub notice: Option<Notice>,
}

#[derive(Debug, Serialize)]
pub struct Notice {
    pub version: String,
    pub build: u32,
    pub url: String,
}

fn load(conn: &Connection) -> Result<State> {
    let json: Option<String> = conn
        .query_row("SELECT value FROM settings WHERE key = ?1", [KEY], |r| {
            r.get(0)
        })
        .optional()?;
    Ok(json
        .and_then(|j| serde_json::from_str(&j).ok())
        .unwrap_or_default())
}

fn save(conn: &Connection, state: &State) -> Result<()> {
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        [KEY, &serde_json::to_string(state)?],
    )?;
    Ok(())
}

fn shown(mut state: State, own_build: u32) -> Updates {
    let (check, dev) = (state.enabled(), state.dev());
    let dismissed = state.dismissed;
    let latest = state.checked().clone();
    // Only a later build; a local build has no number, so there a higher version.
    let newer = latest.build > dismissed
        && if own_build > 0 {
            latest.build > own_build
        } else {
            numbers(&latest.version) > numbers(version::VERSION)
        };
    let notice = (check && newer).then(|| Notice {
        version: latest.version,
        build: latest.build,
        url: format!("{REPO}/releases/{}", if dev { "tag/dev" } else { "latest" }),
    });
    Updates { check, dev, notice }
}

fn numbers(version: &str) -> Vec<u32> {
    version.split('.').map(|p| p.parse().unwrap_or(0)).collect()
}

pub fn status(conn: &Connection) -> Result<Updates> {
    Ok(shown(load(conn)?, version::build()))
}

/// Applies an admin's choices.
pub fn change(
    conn: &Connection,
    check: Option<bool>,
    dev: Option<bool>,
    dismiss: bool,
) -> Result<Updates> {
    let mut state = load(conn)?;
    if let Some(on) = check {
        state.check = Some(on);
    }
    if let Some(dev) = dev {
        state.channel = if dev { "dev" } else { "release" }.into();
    }
    if dismiss {
        state.dismissed = state.checked().build;
    }
    save(conn, &state)?;
    Ok(shown(state, version::build()))
}

/// Asks GitHub, if the check is on and a day has passed. Failures are silent, and wait a day too.
pub async fn check_if_due(db: &Db) {
    let due = db
        .run(|conn| {
            let mut state = load(conn)?;
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let (on, dev) = (state.enabled(), state.dev());
            let last = state.checked().at;
            if !on || (now >= last && now - last < DAY) {
                return Ok(None);
            }
            state.checked().at = now;
            save(conn, &state)?;
            Ok(Some(dev))
        })
        .await;
    let Ok(Some(dev)) = due else {
        return;
    };
    let channel = if dev { "dev" } else { "release" };
    let Ok(Some(text)) = tokio::task::spawn_blocking(move || fetch(channel)).await else {
        return;
    };
    let Some((version, build)) = parse(&text, channel) else {
        return;
    };
    let _ = db
        .run(move |conn| {
            let mut state = load(conn)?;
            let checked = if dev {
                &mut state.dev
            } else {
                &mut state.release
            };
            (checked.version, checked.build) = (version, build);
            save(conn, &state)
        })
        .await;
}

/// The server's background task: looks hourly whether the day's check is due.
pub fn spawn(db: Db) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(3600));
        loop {
            interval.tick().await;
            check_if_due(&db).await;
        }
    });
}

/// `build.json` of a channel; anything unexpected is nothing.
fn parse(text: &str, channel: &str) -> Option<(String, u32)> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    if value.get("channel")?.as_str()? != channel {
        return None;
    }
    let version = value.get("version")?.as_str()?;
    if version.len() > 32 || !version.split('.').all(|p| p.parse::<u32>().is_ok()) {
        return None;
    }
    let build = u32::try_from(value.get("build")?.as_u64()?).ok()?;
    (build > 0).then(|| (version.to_owned(), build))
}

#[cfg(not(target_os = "android"))]
fn fetch(channel: &str) -> Option<String> {
    let url = match channel {
        "dev" => format!("{REPO}/releases/download/dev/build.json"),
        _ => format!("{REPO}/releases/latest/download/build.json"),
    };
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .https_only(true)
        .user_agent("pixelgrove")
        .build()
        .into();
    let mut response = agent.get(url).call().ok()?;
    response
        .body_mut()
        .with_config()
        .limit(64 * 1024)
        .read_to_string()
        .ok()
}

/// PixelG (the only Android build of this crate) has its own check, in Kotlin.
#[cfg(target_os = "android")]
fn fetch(_channel: &str) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(build: u32, dismissed: u32) -> State {
        State {
            check: Some(true),
            channel: "dev".into(),
            dismissed,
            dev: Checked {
                at: 0,
                version: "9.0.0".into(),
                build,
            },
            ..State::default()
        }
    }

    #[test]
    fn only_later_undismissed_builds_are_offered() {
        assert!(shown(state(50, 0), 49).notice.is_some());
        assert!(shown(state(50, 0), 50).notice.is_none());
        assert!(shown(state(50, 0), 51).notice.is_none());
        assert!(shown(state(50, 50), 49).notice.is_none());
        assert!(shown(state(50, 0), 0).notice.is_some());
        let url = shown(state(50, 0), 1).notice.unwrap().url;
        assert_eq!(url, format!("{REPO}/releases/tag/dev"));
    }

    #[test]
    fn build_json_is_read_for_its_own_channel() {
        let text = r#"{"version": "1.2.0", "build": 41, "commit": "abc", "channel": "dev"}"#;
        assert_eq!(parse(text, "dev"), Some(("1.2.0".into(), 41)));
        assert_eq!(parse(text, "release"), None);
        assert_eq!(parse("Not Found", "dev"), None);
    }
}
