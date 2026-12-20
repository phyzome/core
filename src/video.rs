//! An optional reference from a project to a video playing beside it: a
//! portable relative path and a signed offset placing the music against it.
//! Validation is syntactic only and never touches the filesystem.
use serde::{Deserialize, Serialize};

pub(crate) const MAX_PATH_BYTES: usize = 255;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VideoReference {
    pub path: String,
    pub offset_ms: i32,
}

impl VideoReference {
    /// Check that `path` is a portable relative path. No file is opened and no
    /// extension is required: components are separated by single `/`, and may
    /// use only ASCII letters, digits, spaces (not leading or trailing), `.`,
    /// `_` and `-`; components may not be `.` or `..`, end with a dot or space,
    /// or be a Windows device name.
    pub(crate) fn validate(&self) -> Result<(), String> {
        validate_path(&self.path)
    }

    /// Where to seek the video, in milliseconds, when the music timeline is at
    /// `timeline_ms`: the timeline plus the signed offset. `None` when that
    /// would be before zero or beyond `u64::MAX`.
    pub fn seek_ms(&self, timeline_ms: u64) -> Option<u64> {
        timeline_ms.checked_add_signed(i64::from(self.offset_ms))
    }
}

fn validate_path(path: &str) -> Result<(), String> {
    if path.is_empty() {
        return Err("video path is empty".into());
    }
    if path.len() > MAX_PATH_BYTES {
        return Err(format!("video path exceeds {MAX_PATH_BYTES} bytes"));
    }
    if path.starts_with('/') {
        return Err("video path must be relative".into());
    }
    for &byte in path.as_bytes() {
        if byte < 0x20 || byte == 0x7f {
            return Err("video path contains a control character".into());
        }
        if byte == b'\\' {
            return Err("video path uses \\; separate components with /".into());
        }
        if !matches!(
            byte,
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b' ' | b'.' | b'_' | b'-' | b'/'
        ) {
            return Err(format!(
                "video path contains unsupported byte 0x{byte:02x}; allowed are A-Z a-z 0-9 space . _ - and /"
            ));
        }
    }
    for component in path.split('/') {
        if component.is_empty() {
            return Err("video path has an empty component".into());
        }
        if component == "." || component == ".." {
            return Err("video path must not contain . or .. components".into());
        }
        if component.starts_with(' ') {
            return Err(format!(
                "video path component {component:?} starts with a space"
            ));
        }
        if component.ends_with('.') || component.ends_with(' ') {
            return Err(format!(
                "video path component {component:?} ends with a dot or space"
            ));
        }
        if is_reserved(component) {
            return Err(format!(
                "video path component {component:?} is a reserved Windows device name"
            ));
        }
    }
    Ok(())
}

/// `CON`, `PRN`, `AUX`, `NUL`, and `COM0`–`COM9` / `LPT0`–`LPT9` are device
/// names on Windows with or without an extension, in any letter case. The
/// leading part before the first dot is the name Windows checks.
fn is_reserved(component: &str) -> bool {
    let stem = component
        .split('.')
        .next()
        .unwrap_or(component)
        .trim_end_matches(' ');
    let stem = stem.to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference(path: &str, offset_ms: i32) -> VideoReference {
        VideoReference {
            path: path.into(),
            offset_ms,
        }
    }

    fn accepts(path: &str) {
        reference(path, 0)
            .validate()
            .unwrap_or_else(|e| panic!("expected {path:?} to pass: {e}"));
    }

    fn rejects(path: &str) -> String {
        reference(path, 0)
            .validate()
            .expect_err(&format!("expected {path:?} to be rejected"))
    }

    #[test]
    fn accepts_portable_relative_paths() {
        for path in [
            "a",
            "clip.mp4",
            "clip", // No extension is required.
            "clip.anything",
            "my video.mp4", // Internal spaces are allowed.
            "clips/episode 01/final cut.mov",
            "clips/scene 2/take-3_final.v2.mkv",
            "archive.2026/clip",
            "x/y/z",
            "a..b/clip..mp4", // Dots inside a component are not traversal.
            ".hidden/clip.mp4",
            "UPPER/lower/Mixed 09",
        ] {
            accepts(path);
        }
    }

    #[test]
    fn accepts_names_that_only_resemble_reserved_ones() {
        for path in [
            "CONSOLE.mp4",
            "COM10.mp4",
            "LPT10/clip.mp4",
            "aux2.mp4",
            "null.mov",
            "prns/clip.mp4",
            "nul_/clip.mp4",
            "com/clip.mp4",
            "cons.ole/clip.mp4",
            "xcon.mp4",
            "clip/COM",
            "clip/lpt",
        ] {
            accepts(path);
        }
    }

    #[test]
    fn rejects_empty_path() {
        let error = rejects("");
        assert!(error.contains("empty"), "{error}");
    }

    #[test]
    fn rejects_absolute_paths() {
        for path in [
            "/",
            "/clip.mp4",
            "/clips/take.mp4",
            "//server/share/clip.mp4",
            "///a",
        ] {
            let error = rejects(path);
            assert!(error.contains("relative"), "{path:?}: {error}");
        }
    }

    #[test]
    fn rejects_windows_drives_and_separators() {
        for path in ["C:/clip.mp4", "C:clip.mp4", "c:/clips/clip.mp4"] {
            let error = rejects(path);
            assert!(error.contains("unsupported byte"), "{path:?}: {error}");
        }
        for path in [
            "\\clip.mp4",
            "clips\\clip.mp4",
            "clips\\..\\clip.mp4",
            "..\\clip.mp4",
            "\\\\server\\share\\clip.mp4",
            "clips/clip.mp4\\",
        ] {
            let error = rejects(path);
            assert!(
                error.contains("separate components with /"),
                "{path:?}: {error}"
            );
        }
    }

    #[test]
    fn rejects_traversal_and_dot_components() {
        for path in [
            ".",
            "..",
            "./clip.mp4",
            "../clip.mp4",
            "clips/..",
            "clips/../clip.mp4",
            "clips/./clip.mp4",
            "clip.mp4/..",
            "a/../b/c",
        ] {
            let error = rejects(path);
            assert!(error.contains(".."), "{path:?}: {error}");
        }
    }

    #[test]
    fn rejects_empty_components() {
        for path in [
            "clip.mp4/",
            "clips/",
            "clips//clip.mp4",
            "a//",
            "a//b//c",
            "clips/clip.mp4//",
        ] {
            let error = rejects(path);
            assert!(error.contains("empty component"), "{path:?}: {error}");
        }
    }

    #[test]
    fn rejects_leading_spaces_per_component() {
        for path in [
            " clip.mp4",
            "clips/ clip.mp4",
            "clips/  nested/clip.mp4",
            "  ",
        ] {
            let error = rejects(path);
            assert!(error.contains("starts with a space"), "{path:?}: {error}");
        }
    }

    #[test]
    fn rejects_trailing_dots_and_spaces_per_component() {
        for path in [
            "clip.mp4.",
            "clip.mp4 ",
            "clips./clip.mp4",
            "clips /clip.mp4",
            "clips/clip.mp4..",
            "...",
            "clips/.../clip.mp4",
            "a /b.",
            "clips/clip.mp4. ",
        ] {
            let error = rejects(path);
            assert!(
                error.contains("ends with a dot or space"),
                "{path:?}: {error}"
            );
        }
    }

    #[test]
    fn rejects_windows_reserved_device_names() {
        for name in [
            "CON", "prn", "Aux", "nul", "COM0", "com1", "COM9", "LPT0", "lpt1", "LPT9",
        ] {
            for path in [
                name.to_string(),
                format!("{name}.mp4"),
                format!("{name}.tar.gz"),
                format!("{name} .mp4"),
                format!("clips/{name}/clip.mp4"),
                format!("clips/{name}"),
                format!("clips/{name}.mov"),
            ] {
                let error = rejects(&path);
                assert!(error.contains("reserved"), "{path:?}: {error}");
            }
        }
    }

    #[test]
    fn rejects_control_characters() {
        for path in [
            "clip\n.mp4",
            "clip\r.mp4",
            "clip\t.mp4",
            "clip\0.mp4",
            "\x1bclip.mp4",
            "clip\x1f.mp4",
            "clip\x7f.mp4",
        ] {
            let error = rejects(path);
            assert!(error.contains("control character"), "{path:?}: {error}");
        }
    }

    #[test]
    fn rejects_non_ascii_bytes() {
        for path in [
            "café.mp4",
            "clip\u{202e}mp4",
            "日本語/clip.mp4",
            "clip\u{a0}.mp4",
            "clip－.mp4",
            "clip.mp4\u{200b}",
        ] {
            let error = rejects(path);
            assert!(error.contains("unsupported byte"), "{path:?}: {error}");
        }
    }

    #[test]
    fn rejects_punctuation_outside_allowlist() {
        for ch in [
            '<', '>', ':', '"', '|', '?', '*', ';', '&', '$', '!', '\'', '(', ')', '[', ']', '{',
            '}', '+', '=', ',', '@', '#', '%', '^', '~', '`',
        ] {
            let path = format!("clip{ch}name.mp4");
            let error = rejects(&path);
            assert!(error.contains("unsupported byte"), "{path:?}: {error}");
        }
    }

    #[test]
    fn enforces_255_byte_total() {
        let longest = format!("{}.mp4", "a".repeat(251));
        assert_eq!(longest.len(), 255);
        accepts(&longest);

        let split = format!(
            "clips/{}.mov",
            "b".repeat(255 - "clips/".len() - ".mov".len())
        );
        assert_eq!(split.len(), 255);
        accepts(&split);

        let too_long = format!("{}.mp4", "a".repeat(252));
        assert_eq!(too_long.len(), 256);
        let error = rejects(&too_long);
        assert!(error.contains("255"), "{error}");

        let single_component = "c".repeat(256);
        let error = rejects(&single_component);
        assert!(error.contains("255"), "{error}");
    }

    #[test]
    fn serde_round_trip() {
        let reference: VideoReference =
            serde_json::from_str(r#"{"path":"clips/my video.mp4","offset_ms":-1500}"#).unwrap();
        assert_eq!(
            reference,
            VideoReference {
                path: "clips/my video.mp4".into(),
                offset_ms: -1500,
            }
        );
        let value = serde_json::to_value(&reference).unwrap();
        assert_eq!(
            value,
            serde_json::json!({"path": "clips/my video.mp4", "offset_ms": -1500})
        );
        let text = serde_json::to_string(&reference).unwrap();
        assert_eq!(
            serde_json::from_str::<VideoReference>(&text).unwrap(),
            reference
        );
    }

    #[test]
    fn serde_denies_unknown_and_missing_fields() {
        for bad in [
            r#"{"path":"a.mp4","offset_ms":0,"extra":1}"#,
            r#"{"path":"a.mp4","offset_ms":0,"loop":true}"#,
            r#"{"offset_ms":0}"#,
            r#"{"path":"a.mp4"}"#,
            r#"{"path":7,"offset_ms":0}"#,
            r#"{"path":null,"offset_ms":0}"#,
            r#"{"path":"a.mp4","offset_ms":"0"}"#,
            r#"{"path":"a.mp4","offset_ms":1.5}"#,
            r#"{"path":"a.mp4","offset_ms":2147483648}"#,
            r#"{"path":"a.mp4","offset_ms":-2147483649}"#,
            r#"[]"#,
        ] {
            assert!(
                serde_json::from_str::<VideoReference>(bad).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn serde_accepts_i32_offset_limits_and_leaves_path_validation_explicit() {
        for (text, offset) in [
            (r#"{"path":"a.mp4","offset_ms":2147483647}"#, i32::MAX),
            (r#"{"path":"a.mp4","offset_ms":-2147483648}"#, i32::MIN),
        ] {
            let reference: VideoReference = serde_json::from_str(text).unwrap();
            assert_eq!(reference.offset_ms, offset);
            reference.validate().unwrap();
        }
        // Deserialization is structural; callers must validate before use.
        let unvalidated: VideoReference =
            serde_json::from_str(r#"{"path":"../outside.mp4","offset_ms":0}"#).unwrap();
        assert!(unvalidated.validate().is_err());
    }

    #[test]
    fn seek_adds_zero_offset() {
        for ms in [0, 1, 48_000, u64::MAX - 1, u64::MAX] {
            assert_eq!(reference("clip.mp4", 0).seek_ms(ms), Some(ms));
        }
    }

    #[test]
    fn seek_adds_positive_offset_and_checks_overflow() {
        let r = reference("clip.mp4", 1_500);
        assert_eq!(r.seek_ms(0), Some(1_500));
        assert_eq!(r.seek_ms(2_000), Some(3_500));
        assert_eq!(r.seek_ms(u64::MAX - 1_500), Some(u64::MAX));
        assert_eq!(r.seek_ms(u64::MAX - 1_499), None);
        assert_eq!(r.seek_ms(u64::MAX), None);

        let r = reference("clip.mp4", i32::MAX);
        assert_eq!(r.seek_ms(0), Some(i32::MAX as u64));
        assert_eq!(r.seek_ms(u64::MAX - i32::MAX as u64), Some(u64::MAX));
        assert_eq!(r.seek_ms(u64::MAX - i32::MAX as u64 + 1), None);
        assert_eq!(r.seek_ms(u64::MAX), None);
    }

    #[test]
    fn seek_adds_negative_offset_and_refuses_before_zero() {
        let r = reference("clip.mp4", -1_500);
        assert_eq!(r.seek_ms(0), None);
        assert_eq!(r.seek_ms(1_499), None);
        assert_eq!(r.seek_ms(1_500), Some(0));
        assert_eq!(r.seek_ms(2_500), Some(1_000));
        assert_eq!(r.seek_ms(u64::MAX), Some(u64::MAX - 1_500));

        let r = reference("clip.mp4", i32::MIN);
        assert_eq!(r.seek_ms(0), None);
        assert_eq!(r.seek_ms(2_147_483_647), None);
        assert_eq!(r.seek_ms(2_147_483_648), Some(0));
        assert_eq!(r.seek_ms(u64::MAX), Some(u64::MAX - 2_147_483_648));
    }

    #[test]
    fn seek_is_pure_signed_addition_regardless_of_path() {
        let r = reference("../not portable.mp4", -10);
        assert!(r.validate().is_err());
        assert_eq!(r.seek_ms(10), Some(0));
        assert_eq!(r.seek_ms(9), None);
    }
}
