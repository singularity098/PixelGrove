//! Which build this is: the version from Cargo.toml, the build number (CI's Docker workflow run
//! number) and the channel, both set when compiling (`APP_BUILD`, `APP_CHANNEL`).

pub use crate::server::VERSION;

/// CI's build number, 0 for a build by hand.
pub fn build() -> u32 {
    option_env!("APP_BUILD")
        .and_then(|b| b.parse().ok())
        .unwrap_or(0)
}

/// "release", "dev" or, for a build by hand, "local".
pub fn channel() -> &'static str {
    match (build(), option_env!("APP_CHANNEL")) {
        (0, _) => "local",
        (_, Some("release")) => "release",
        (_, Some("dev")) => "dev",
        _ => "local",
    }
}

/// What About and the startup log say: "Version 0.1.0 · Build 368 · Dev", a release without the
/// channel, or "Version 0.1.0 · Local build".
pub fn line() -> String {
    line_for(VERSION, build(), channel())
}

fn line_for(version: &str, build: u32, channel: &str) -> String {
    match channel {
        "release" if build > 0 => format!("Version {version} · Build {build}"),
        "dev" if build > 0 => format!("Version {version} · Build {build} · Dev"),
        _ => format!("Version {version} · Local build"),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn says_version_build_and_channel() {
        let line = super::line_for;
        assert_eq!(line("0.1.0", 68, "dev"), "Version 0.1.0 · Build 68 · Dev");
        assert_eq!(line("1.0.0", 412, "release"), "Version 1.0.0 · Build 412");
        assert_eq!(line("0.1.0", 0, "local"), "Version 0.1.0 · Local build");
    }
}
