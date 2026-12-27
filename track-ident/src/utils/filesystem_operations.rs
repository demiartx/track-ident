use app_dirs::{AppDataType::*, AppInfo, get_app_root};
use directories::ProjectDirs;
use std::error::Error;
use std::fs::create_dir_all;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

const QUALIFIER: &str = "";
const ORGANIZATION: &str = "track-ident";
const APPLICATION: &str = "track-ident";

static PROJECT_DIRS: LazyLock<ProjectDirs> =
    LazyLock::new(|| ProjectDirs::from(QUALIFIER, ORGANIZATION, APPLICATION).unwrap());

pub fn obtain_recognition_history_csv_path() -> Result<PathBuf, Box<dyn Error>> {
    let mut csv_path = obtain_data_directory()?;
    csv_path.push("song_history.csv");
    Ok(csv_path)
}

pub fn obtain_favorites_csv_path() -> Result<PathBuf, Box<dyn Error>> {
    let mut csv_path = obtain_data_directory()?;
    csv_path.push("favorites.csv");
    Ok(csv_path)
}

pub fn obtain_preferences_file_path() -> Result<PathBuf, Box<dyn Error>> {
    let mut preferences_file_path = obtain_preferences_directory()?;
    preferences_file_path.push("preferences.toml");
    Ok(preferences_file_path)
}

fn obtain_data_directory() -> Result<PathBuf, Box<dyn Error>> {
    let data_dir = PROJECT_DIRS.data_dir();
    if !data_dir.exists() {
        let old_dir = get_old_data_dir_path()?;
        if old_dir.exists() {
            migrate_legacy_data_directory(&old_dir, data_dir)?;
        } else {
            create_dir_all(data_dir)?;
        }
    }
    Ok(data_dir.to_path_buf())
}

fn migrate_legacy_data_directory(old_dir: &Path, data_dir: &Path) -> Result<(), Box<dyn Error>> {
    create_dir_all(data_dir.parent().unwrap_or(data_dir))?;
    {
        // Starting with an empty history is better than not starting, so a
        // failed copy is only logged, but the data directory must exist for
        // the history and favorites to be saved
        if let Err(error) = copy_directory_contents(old_dir, data_dir) {
            log::warn!(
                "Could not copy {} to {}: {}",
                old_dir.display(),
                data_dir.display(),
                error
            );
        }
        create_dir_all(data_dir)?;
    }
    Ok(())
}

/// Copy what `from` contains into `to`, which must not exist yet but whose
/// parent must. Without `content_only`, fs_extra would copy into
/// `to/<last component of from>` and fail, as `to` doesn't exist.
fn copy_directory_contents(from: &Path, to: &Path) -> Result<(), Box<dyn Error>> {
    let options = fs_extra::dir::CopyOptions::new().content_only(true);
    fs_extra::dir::copy(from, to, &options)?;
    Ok(())
}

fn obtain_preferences_directory() -> Result<PathBuf, Box<dyn Error>> {
    let preferences_dir = PROJECT_DIRS.preference_dir();
    if !preferences_dir.exists() {
        create_dir_all(preferences_dir)?;
    }
    Ok(preferences_dir.to_path_buf())
}

/// Write PATH through WRITE, into a temporary file of the same directory that
/// replaces PATH only once it is complete. Writing PATH directly truncates it
/// first, so an error or a crash midway would leave the history, the
/// favorites or the preferences cut short.
pub fn write_atomically(
    path: &Path,
    write: impl FnOnce(&mut std::fs::File) -> Result<(), Box<dyn Error>>,
) -> Result<(), Box<dyn Error>> {
    let directory = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    write(file.as_file_mut())?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

/// The audio file that a command line subcommand reads: the given file, or a
/// temporary copy of the standard input when the file is `-`. The decoders
/// seek in their input, which a pipe doesn't allow, hence the copy.
pub struct AudioInput {
    path: PathBuf,
    // Deletes the copy of the standard input when dropped
    _stdin_copy: Option<tempfile::TempPath>,
}

impl AudioInput {
    pub fn new(input_file: &Path) -> std::io::Result<AudioInput> {
        if input_file != Path::new("-") {
            return Ok(AudioInput {
                path: input_file.to_path_buf(),
                _stdin_copy: None,
            });
        }
        let stdin_copy = copy_to_temp_file(std::io::stdin().lock(), &std::env::temp_dir())?;
        Ok(AudioInput {
            path: stdin_copy.to_path_buf(),
            _stdin_copy: Some(stdin_copy),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

fn copy_to_temp_file(
    mut reader: impl std::io::Read,
    directory: &Path,
) -> std::io::Result<tempfile::TempPath> {
    let mut file = tempfile::Builder::new()
        .prefix("track-ident-stdin-")
        .tempfile_in(directory)?;
    std::io::copy(&mut reader, &mut file)?;
    Ok(file.into_temp_path())
}

// Backwards compatibility
fn get_old_data_dir_path() -> Result<PathBuf, Box<dyn Error>> {
    let app_info = AppInfo {
        name: "track-ident",
        author: "track-ident",
    };

    Ok(get_app_root(UserData, &app_info)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A fresh, empty directory under the system temporary directory
    fn scratch_directory(name: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("track-ident-test-{}-{}", std::process::id(), name));
        let _ = fs::remove_dir_all(&path);
        create_dir_all(&path).unwrap();
        path
    }

    /// The layout left by older track-ident versions: a data directory holding
    /// the history, the favorites and a subdirectory
    fn legacy_data_directory(root: &Path) -> PathBuf {
        let old_dir = root.join("old").join("track-ident").join("track-ident");
        create_dir_all(old_dir.join("nested")).unwrap();
        fs::write(old_dir.join("song_history.csv"), "song_name\nhistory\n").unwrap();
        fs::write(old_dir.join("favorites.csv"), "song_name\nfavorite\n").unwrap();
        fs::write(old_dir.join("nested").join("file.txt"), "nested").unwrap();
        old_dir
    }

    fn assert_legacy_files_are_in(data_dir: &Path) {
        assert_eq!(
            fs::read_to_string(data_dir.join("song_history.csv")).unwrap(),
            "song_name\nhistory\n"
        );
        assert_eq!(
            fs::read_to_string(data_dir.join("favorites.csv")).unwrap(),
            "song_name\nfavorite\n"
        );
        assert_eq!(
            fs::read_to_string(data_dir.join("nested").join("file.txt")).unwrap(),
            "nested"
        );
        assert!(!data_dir.join("track-ident").exists());
    }

    #[test]
    fn an_atomic_write_replaces_the_file_once_complete() {
        let root = scratch_directory("atomic");
        let path = root.join("song_history.csv");
        fs::write(&path, "old").unwrap();

        write_atomically(&path, |file| {
            use std::io::Write;
            file.write_all(b"new")?;
            Ok(())
        })
        .unwrap();

        assert_eq!(fs::read_to_string(&path).unwrap(), "new");
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_failed_atomic_write_keeps_the_previous_file() {
        let root = scratch_directory("atomic-failed");
        let path = root.join("song_history.csv");
        fs::write(&path, "old").unwrap();

        let result = write_atomically(&path, |file| {
            use std::io::Write;
            file.write_all(b"partial")?;
            Err("serialization failed".into())
        });

        assert!(result.is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "old");
        // The temporary file is removed too
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn migration_creates_missing_parents_and_keeps_the_legacy_files() {
        let root = scratch_directory("migration");
        let old_dir = legacy_data_directory(&root);
        let data_dir = root.join("new").join("track-ident").join("track-ident");

        migrate_legacy_data_directory(&old_dir, &data_dir).unwrap();

        assert!(data_dir.is_dir());
        assert_legacy_files_are_in(&data_dir);
        // The history can then be written where track-ident expects it
        csv::Writer::from_path(data_dir.join("song_history.csv"))
            .unwrap()
            .flush()
            .unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn copy_puts_the_contents_directly_into_the_new_directory() {
        let root = scratch_directory("copy");
        let old_dir = legacy_data_directory(&root);
        let data_dir = root.join("new").join("track-ident");
        create_dir_all(data_dir.parent().unwrap()).unwrap();

        copy_directory_contents(&old_dir, &data_dir).unwrap();

        assert!(data_dir.is_dir());
        assert_legacy_files_are_in(&data_dir);
        // The legacy directory is left untouched
        assert_legacy_files_are_in(&old_dir);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn copy_reports_a_missing_legacy_directory() {
        let root = scratch_directory("copy-missing");
        let data_dir = root.join("track-ident");

        assert!(copy_directory_contents(&root.join("missing"), &data_dir).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn audio_inputs_other_than_a_dash_are_read_as_they_are() {
        let input = AudioInput::new(Path::new("song.mp3")).unwrap();
        assert_eq!(input.path(), Path::new("song.mp3"));
        let input = AudioInput::new(Path::new("./-")).unwrap();
        assert_eq!(input.path(), Path::new("./-"));
    }

    #[test]
    fn the_standard_input_copy_holds_all_of_it_and_is_deleted_when_dropped() {
        let root = scratch_directory("stdin-copy");
        // Bigger than the buffer of `io::copy`
        let contents: Vec<u8> = (0..100_000u32).map(|i| i as u8).collect();

        let copy = copy_to_temp_file(&contents[..], &root).unwrap();
        let path = copy.to_path_buf();
        assert!(path.starts_with(&root));
        assert_eq!(fs::read(&path).unwrap(), contents);

        drop(copy);
        assert!(!path.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_empty_standard_input_gives_an_empty_copy() {
        let root = scratch_directory("stdin-empty");
        let copy = copy_to_temp_file(std::io::empty(), &root).unwrap();
        assert_eq!(fs::read(&copy).unwrap(), b"");
        drop(copy);
        fs::remove_dir_all(root).unwrap();
    }
}
