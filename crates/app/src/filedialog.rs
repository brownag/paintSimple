//! The system's Open and Save As windows, through `window`. Which types a
//! window lists first and which one it reports are SDL's business; the
//! flows in `files` speak of a type by its 1-based place in their list.

use std::path::{Path, PathBuf};

use crate::files::host::{open_file, save_file};

/// A file type a dialog lists: its name ("PNG (*.png)") and patterns
/// ("*.png", several joined by `;`).
pub type FileType = (String, String);

/// The Open window: an existing file, `None` on Cancel. It starts in
/// `folder` when given, else where the system chooses.
pub fn open(title: &str, types: &[FileType], folder: Option<&Path>) -> Option<PathBuf> {
    open_file(title, types, folder)
}

/// The Save As window, starting at `path`: the chosen path and the 1-based
/// place in `types` of the type chosen, `None` on Cancel. SDL takes no type
/// to start with, so the type at `type_index` is listed first; it is also
/// the answer where the system does not tell which type was chosen.
pub fn save(title: &str, types: &[FileType], type_index: usize, path: &Path) -> Option<(PathBuf, usize)> {
    let first = type_index.clamp(1, types.len().max(1)) - 1;
    let mut order: Vec<usize> = (0..types.len()).collect();
    order.sort_by_key(|&i| i != first);
    let listed: Vec<FileType> = order.iter().map(|&i| types[i].clone()).collect();
    let (path, picked) = save_file(title, &listed, Some(path))?;
    let chosen = picked.and_then(|p| order.get(p).copied()).unwrap_or(first);
    Some((path, chosen + 1))
}
