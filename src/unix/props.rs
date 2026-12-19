//! Media details (duration, camera, author…) come from Windows' property
//! system; other systems show the basics Cairn reads itself.

use std::path::Path;

use crate::fs::entry::Category;

pub fn metadata(_path: &Path, _cat: Category) -> Vec<(String, String)> {
    vec![]
}
