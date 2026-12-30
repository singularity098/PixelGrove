# CLAUDE.md

An ultra-light, fast, self-hosted photo and video library written in Rust.

## Git workflow
- Solo project: commit and push directly to `main`. No feature branches or PRs
  unless the owner explicitly asks.
- If the session starts on its own branch (common in Claude Code on the web), don't
  commit to or push that branch. Commit on `main` (or push with `git push origin HEAD:main`).

## Android and server parity
- The server and Android apps keep feature parity. Make every feature addition or change in
  both in the same piece of work, without being asked, adapted to each platform (e.g. touch
  instead of mouse, a menu button for a right-click), even if the request names only one.
- Exceptions: the owner says the other app shouldn't change, or the platform can't support
  the feature. Record them in the README so they aren't mistaken for gaps. If unsure whether
  something belongs on both, ask.
- When finishing, say which platforms the change covers.

## Release signing
- The workflow signs the APK with the release key from repository secrets.
  Don't generate or commit a keystore, or change the signing setup, without asking.