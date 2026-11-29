//! Validation for paths embedded in shell archives.

use std::io;
use std::path::{Component, Path};

/// Validates a relative symlink target against the archive root.
///
/// The link name must be a relative archive member path. Targets may contain
/// `..` only when resolving them from the link's parent stays inside the
/// archive root. This is lexical validation; it does not resolve existing
/// filesystem symlinks.
///
/// ```
/// use std::path::Path;
/// use sharutils_core::archive_path::validate_link_target;
/// assert!(validate_link_target(Path::new("dir/link"), Path::new("../file")).is_ok());
/// assert!(validate_link_target(Path::new("link"), Path::new("../file")).is_err());
/// ```
pub fn validate_link_target(member: &Path, target: &Path) -> io::Result<()> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "unsafe symbolic link target");
    let name = target.to_str().ok_or_else(invalid)?;
    if name.is_empty() || name.chars().any(char::is_control) {
        return Err(invalid());
    }
    let parent = member.parent().ok_or_else(invalid)?;
    let mut depth = 0usize;
    for component in parent.components() {
        match component {
            Component::Normal(_) => depth += 1,
            Component::CurDir => {}
            _ => return Err(invalid()),
        }
    }
    for component in target.components() {
        match component {
            Component::Normal(_) => depth += 1,
            Component::CurDir => {}
            Component::ParentDir => depth = depth.checked_sub(1).ok_or_else(invalid)?,
            _ => return Err(invalid()),
        }
    }
    Ok(())
}
