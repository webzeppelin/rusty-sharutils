use sharutils_core::archive_path::validate_link_target;
use std::path::Path;

#[test]
fn accepts_relative_links_that_remain_inside_archive() {
    assert!(validate_link_target(Path::new("tree/sub/link"), Path::new("../file")).is_ok());
    assert!(validate_link_target(Path::new("link"), Path::new("file")).is_ok());
}

#[test]
fn rejects_absolute_and_escaping_symbolic_link_targets() {
    assert!(validate_link_target(Path::new("link"), Path::new("../outside")).is_err());
    assert!(validate_link_target(Path::new("tree/link"), Path::new("../../outside")).is_err());
    assert!(validate_link_target(Path::new("tree/link"), Path::new("/outside")).is_err());
    assert!(validate_link_target(Path::new("tree/link"), Path::new("bad\nname")).is_err());
}
