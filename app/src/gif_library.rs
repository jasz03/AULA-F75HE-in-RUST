//! The folder that keeps a copy of every imported GIF.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

/// Removed GIFs are moved here, not deleted.
const REMOVED: &str = "removed";

/// All saved GIFs, by name. A folder that does not exist yet is empty.
pub fn list(folder: &Path) -> Vec<PathBuf> {
    let files = fs::read_dir(folder).into_iter().flatten().flatten();
    let mut gifs: Vec<_> = files
        .map(|file| file.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|end| end.eq_ignore_ascii_case("gif"))
        })
        .collect();
    gifs.sort();
    gifs
}

/// Copies a GIF into the folder. Never replaces a different GIF of the same name, and
/// does not store the same one twice.
pub fn add(folder: &Path, file: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(folder)?;
    let data = fs::read(file)?;
    for place in places(folder, file) {
        if !place.exists() {
            fs::write(&place, data)?;
            return Ok(place);
        }
        if fs::read(&place)? == data {
            return Ok(place);
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// Writes a GIF made in this app and returns its file name. `own` replaces the file of that
/// name, which is moved away first. Otherwise a taken name gets a number.
pub fn save(folder: &Path, name: &str, data: &[u8], own: bool) -> io::Result<String> {
    fs::create_dir_all(folder)?;
    let wanted = folder.join(name);
    if own && wanted.exists() {
        remove(folder, &wanted)?;
    }
    let free = places(folder, &wanted).find(|place| !place.exists());
    let place = free.ok_or(io::ErrorKind::AlreadyExists)?;
    fs::write(&place, data)?;
    Ok(place
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned())
}

pub fn remove(folder: &Path, file: &Path) -> io::Result<()> {
    let removed = folder.join(REMOVED);
    fs::create_dir_all(&removed)?;
    let free = places(&removed, file).find(|place| !place.exists());
    fs::rename(file, free.ok_or(io::ErrorKind::AlreadyExists)?)
}

/// `name.gif`, `name (2).gif`, `name (3).gif` and so on.
fn places(folder: &Path, file: &Path) -> impl Iterator<Item = PathBuf> {
    let stem = file.file_stem().unwrap_or_default().to_string_lossy();
    let first = folder.join(format!("{stem}.gif"));
    let more = (2..1000).map(move |number| format!("{stem} ({number}).gif"));
    std::iter::once(first).chain(more.map(|name| folder.join(name)).collect::<Vec<_>>())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gif_is_kept_once_and_never_replaces_another() {
        let dir = tempfile::tempdir().unwrap();
        let (library, file) = (dir.path().join("gifs"), dir.path().join("Waves.GIF"));
        assert!(list(&library).is_empty());
        fs::write(&file, "one").unwrap();
        let first = add(&library, &file).unwrap();
        assert_eq!(add(&library, &file).unwrap(), first);
        assert_eq!(add(&library, &first).unwrap(), first);
        fs::write(&file, "two").unwrap();
        let second = add(&library, &file).unwrap();
        assert_eq!(fs::read(&first).unwrap(), b"one");
        assert_eq!(fs::read(&second).unwrap(), b"two");
        assert_eq!(list(&library).len(), 2);
    }

    #[test]
    fn saving_replaces_only_the_own_file_and_keeps_the_old_one() {
        let dir = tempfile::tempdir().unwrap();
        let save = |data: &[u8], own| save(dir.path(), "a.gif", data, own).unwrap();
        assert_eq!(save(b"one", true), "a.gif");
        assert_eq!(save(b"two", false), "a (2).gif");
        assert_eq!(save(b"three", true), "a.gif");
        assert_eq!(fs::read(dir.path().join("a.gif")).unwrap(), b"three");
        let old = dir.path().join(REMOVED).join("a.gif");
        assert_eq!(fs::read(old).unwrap(), b"one");
    }

    #[test]
    fn a_removed_gif_is_moved_not_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.gif");
        for text in ["one", "two"] {
            fs::write(&file, text).unwrap();
            remove(dir.path(), &file).unwrap();
        }
        assert!(list(dir.path()).is_empty());
        assert_eq!(list(&dir.path().join(REMOVED)).len(), 2);
    }
}
