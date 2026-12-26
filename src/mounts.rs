//! The mounted volumes, from the kernel.

use std::path::PathBuf;

/// Mount points, from `/proc/self/mountinfo` (empty where that doesn't exist).
pub fn mount_points() -> Vec<PathBuf> {
    std::fs::read_to_string("/proc/self/mountinfo")
        .map(|info| {
            info.lines()
                .filter_map(|line| line.split(' ').nth(4))
                .map(|p| PathBuf::from(unescape_mount_path(p)))
                .collect()
        })
        .unwrap_or_default()
}

/// Mount paths escape spaces, tabs, newlines and backslashes as octal (`\040`).
fn unescape_mount_path(path: &str) -> String {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\'
            && i + 3 < bytes.len()
            && let Some(code) = std::str::from_utf8(&bytes[i + 1..i + 4])
                .ok()
                .and_then(|octal| u8::from_str_radix(octal, 8).ok())
        {
            out.push(code);
            i += 4;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::unescape_mount_path;

    #[test]
    fn mount_paths_are_unescaped() {
        assert_eq!(
            unescape_mount_path(r"/media/My\040Photos"),
            "/media/My Photos"
        );
        assert_eq!(unescape_mount_path("/media/plain"), "/media/plain");
        assert_eq!(unescape_mount_path(r"/media/\é"), r"/media/\é");
    }
}
