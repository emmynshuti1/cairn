//! Media details (duration, camera, author…) come from Windows' property
//! system; other systems show the basics Cairn reads itself.

use std::path::Path;

use crate::fs::columns::Col;
use crate::fs::entry::Category;

pub fn metadata(_path: &Path, _cat: Category) -> Vec<(String, String)> {
    vec![]
}

pub fn all(path: &Path, cat: Category) -> Vec<(String, String)> {
    metadata(path, cat)
}

/// Cairn itself reads the size of pictures; other details aren't known here.
pub fn columns(_path: &Path, _cat: Category) -> Vec<(Col, String)> {
    vec![]
}
