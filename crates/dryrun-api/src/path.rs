use std::fmt;
use std::ops::Deref;
use std::str::FromStr;

use crate::error::{Error, PathErrorReason};

/// Validated, root-relative path using forward slashes.
///
/// Rejects absolute paths, Windows drive prefixes, backslashes, NUL bytes,
/// empty segments, `.` and `..` so engine and UI code share one canonical form.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RelPath(String);

impl RelPath {
    pub fn new(raw: impl Into<String>) -> Result<Self, Error> {
        let path = raw.into();
        validate_rel_path(&path).map_err(|reason| Error::InvalidPath {
            path: path.clone(),
            reason,
        })?;
        Ok(Self(path))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn into_string(self) -> String {
        self.0
    }
}

fn validate_rel_path(path: &str) -> Result<(), PathErrorReason> {
    if path.is_empty() {
        return Err(PathErrorReason::Empty);
    }
    if path.contains('\0') {
        return Err(PathErrorReason::NulByte);
    }
    if path.starts_with('/') {
        return Err(PathErrorReason::Absolute);
    }
    if path.contains('\\') {
        return Err(PathErrorReason::Backslash);
    }
    if has_windows_drive_prefix(path) {
        return Err(PathErrorReason::Absolute);
    }

    for segment in path.split('/') {
        match segment {
            "" => return Err(PathErrorReason::EmptySegment),
            "." => return Err(PathErrorReason::CurrentDirSegment),
            ".." => return Err(PathErrorReason::ParentTraversal),
            _ => {}
        }
    }

    Ok(())
}

fn has_windows_drive_prefix(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

impl fmt::Display for RelPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for RelPath {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Deref for RelPath {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl TryFrom<&str> for RelPath {
    type Error = Error;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl TryFrom<String> for RelPath {
    type Error = Error;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl FromStr for RelPath {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::new(s)
    }
}

#[cfg(test)]
mod tests {
    use super::RelPath;
    use crate::error::{Error, PathErrorReason};

    #[test]
    fn accepts_valid_relative_paths() {
        for valid in [
            "a",
            "src/lib.rs",
            "crates/dryrun-api/src/path.rs",
            ".gitignore",
        ] {
            let parsed = RelPath::new(valid);
            assert!(parsed.is_ok(), "expected `{valid}` to be valid");
            assert_eq!(parsed.as_ref().map(RelPath::as_str), Ok(valid));
        }
    }

    #[test]
    fn rejects_invalid_paths_with_reason_and_offending_path() {
        let cases = [
            ("", PathErrorReason::Empty),
            ("/etc/passwd", PathErrorReason::Absolute),
            ("C:foo", PathErrorReason::Absolute),
            ("C:/foo/bar", PathErrorReason::Absolute),
            (r"src\lib.rs", PathErrorReason::Backslash),
            ("..", PathErrorReason::ParentTraversal),
            ("a/../b", PathErrorReason::ParentTraversal),
            ("a/..", PathErrorReason::ParentTraversal),
            (".", PathErrorReason::CurrentDirSegment),
            ("./src/lib.rs", PathErrorReason::CurrentDirSegment),
            ("src//lib.rs", PathErrorReason::EmptySegment),
            ("src/", PathErrorReason::EmptySegment),
            ("a\0b", PathErrorReason::NulByte),
        ];

        for (raw, expected_reason) in cases {
            let expected = Error::InvalidPath {
                path: raw.to_owned(),
                reason: expected_reason,
            };
            let result = RelPath::new(raw);
            assert_eq!(result, Err(expected.clone()));
            if let Err(err) = result {
                assert_eq!(err.path(), Some(raw));
            }
        }
    }
}
