//! Name audio files after their song, as `Artist - Title.mp3`.

use gettextrs::gettext;
use std::error::Error;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The characters that the name of a file can't have on Windows. They are
/// left out of the names on every system, so that the files can be copied
/// to any disk.
const FORBIDDEN_CHARACTERS: &[char] = &['<', '>', ':', '/', '\\', '|', '?', '*'];

/// The names that Windows keeps for its devices, whatever follows their
/// first dot
const RESERVED_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// The most bytes that the name of a song takes in the name of a file. File
/// systems allow 255 bytes or characters: this leaves room for the
/// extension, and for the path of the directory on Windows.
const MAX_STEM_BYTES: usize = 180;

/// How many files of the same directory can be named after the same song:
/// `Artist - Title`, `Artist - Title (2)`...
const MAX_SAME_NAMES: u32 = 99;

/// The name of the file of a song without its extension: `Artist - Title`,
/// or `Title` when the artist is not known. The characters that a file name
/// can't have are replaced. This is `None` when there is no title to name
/// the file after.
pub fn song_file_stem(artist: &str, title: &str) -> Option<String> {
    let artist = without_forbidden_characters(artist);
    let title = without_forbidden_characters(title);
    if title.is_empty() {
        return None;
    }

    let mut stem = if artist.is_empty() {
        title
    } else {
        format!("{} - {}", artist, title)
    };

    if stem.len() > MAX_STEM_BYTES {
        let mut end = MAX_STEM_BYTES;
        while !stem.is_char_boundary(end) {
            end -= 1;
        }
        stem.truncate(end);
    }
    // A name that starts with a dot is a hidden file on Unix
    let stem = stem.trim_start_matches(['.', ' ']).trim_end().to_string();

    let device = stem.split('.').next().unwrap_or_default().trim_end();
    if RESERVED_NAMES
        .iter()
        .any(|reserved| device.eq_ignore_ascii_case(reserved))
    {
        return Some(format!("_{}", stem));
    }
    (!stem.is_empty()).then_some(stem)
}

/// TEXT with the characters that a file name can't have replaced, and with
/// single spaces between its words
fn without_forbidden_characters(text: &str) -> String {
    let replaced: String = text
        .chars()
        .map(|character| match character {
            '"' => '\'',
            character if FORBIDDEN_CHARACTERS.contains(&character) => '_',
            character if character.is_control() => ' ',
            character => character,
        })
        .collect();

    replaced.split_whitespace().collect::<Vec<&str>>().join(" ")
}

/// Rename the file at PATH after its song, as `Artist - Title`, in the
/// directory where it is and with the extension that it has. Return its new
/// path, or `None` when this is the name that it has already.
///
/// A file is never replaced: when another one has the name, a number is
/// added to it, as in `Artist - Title (2).mp3`.
pub fn rename_after_song(
    path: &Path,
    artist: &str,
    title: &str,
) -> Result<Option<PathBuf>, Box<dyn Error>> {
    let Some(mut stem) = song_file_stem(artist, title) else {
        return Err(gettext("The song has no title to name the file after").into());
    };
    let extension = path.extension();
    if extension.is_none() {
        // Windows drops the dots that end a name
        stem = stem.trim_end_matches(['.', ' ']).to_string();
        if stem.is_empty() {
            return Err(gettext("The song has no title to name the file after").into());
        }
    }

    for number in 1..=MAX_SAME_NAMES {
        let mut name = OsString::from(&stem);
        if number > 1 {
            name.push(format!(" ({})", number));
        }
        if let Some(extension) = extension {
            name.push(".");
            name.push(extension);
        }
        let new_path = path.with_file_name(name);

        if new_path == path {
            return Ok(None);
        }
        // The name may be the one of the file itself in another case, where
        // the case of the names doesn't count: the file then gets the case
        // of the song
        let is_taken = new_path.symlink_metadata().is_ok();
        if is_taken && !is_same_file(path, &new_path) {
            continue;
        }
        std::fs::rename(path, &new_path)?;
        return Ok(Some(new_path));
    }
    Err(gettext("Too many files have the name of this song").into())
}

fn is_same_file(first: &Path, second: &Path) -> bool {
    match (std::fs::canonicalize(first), std::fs::canonicalize(second)) {
        (Ok(first), Ok(second)) => first == second,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::tag_writer::test_files::scratch_directory;
    use crate::utils::track_matching::FileHints;

    #[test]
    fn a_file_is_named_after_the_artist_and_the_title() {
        assert_eq!(
            song_file_stem("Daft Punk", "Around the World").as_deref(),
            Some("Daft Punk - Around the World")
        );
        assert_eq!(
            song_file_stem("Beyoncé", "Déjà Vu (feat. JAY-Z)").as_deref(),
            Some("Beyoncé - Déjà Vu (feat. JAY-Z)")
        );
        assert_eq!(
            song_file_stem("  Artist ", " Some\ttitle \n").as_deref(),
            Some("Artist - Some title")
        );
        // Without an artist, or without a title
        assert_eq!(song_file_stem("", "Title").as_deref(), Some("Title"));
        assert_eq!(song_file_stem("Artist", ""), None);
        assert_eq!(song_file_stem("Artist", "  "), None);
    }

    #[test]
    fn the_characters_that_a_file_name_cannot_have_are_replaced() {
        assert_eq!(
            song_file_stem("AC/DC", "Who Made Who?").as_deref(),
            Some("AC_DC - Who Made Who_")
        );
        assert_eq!(
            song_file_stem("Artist", "Mission: Impossible \"Theme\" <1/2> a\\b|c*").as_deref(),
            Some("Artist - Mission_ Impossible 'Theme' _1_2_ a_b_c_")
        );
        // Nothing that makes a hidden file, or the name of a device
        assert_eq!(
            song_file_stem("", "...And Justice for All").as_deref(),
            Some("And Justice for All")
        );
        assert_eq!(song_file_stem("", "Con").as_deref(), Some("_Con"));
        assert_eq!(song_file_stem("", "NUL.wav").as_deref(), Some("_NUL.wav"));
        assert_eq!(song_file_stem("", "Console").as_deref(), Some("Console"));
        assert_eq!(song_file_stem("", "???"), Some("___".to_string()));
        assert_eq!(song_file_stem("", " . "), None);
    }

    #[test]
    fn a_long_name_is_cut_between_two_characters() {
        let stem = song_file_stem("Artist", &"é".repeat(300)).unwrap();
        assert!(stem.len() <= MAX_STEM_BYTES);
        assert!(stem.starts_with("Artist - ééé"));
        assert!(stem.ends_with('é'));
    }

    #[test]
    fn the_name_that_a_file_gets_agrees_with_its_song() {
        // A file that was renamed is checked against its name the next time
        // that it is recognized
        for (artist, title) in [
            ("Daft Punk", "Around the World"),
            ("AC/DC", "T.N.T."),
            ("The Smashing Pumpkins", "1979"),
            ("Prince", "7"),
            ("U2", "One"),
            ("Someone", "Song - Remastered 2011"),
            ("Someone", "Run - Live"),
            ("Someone", "What's Up?"),
            ("Someone", "Title (feat. Other) [Extended Mix]"),
            ("Someone", "Track 5"),
            ("Stupeflip", "Stupeflip vite !!!"),
            ("YOASOBI", "夜に駆ける"),
            ("", "Title Alone"),
        ] {
            let name = format!("{}.flac", song_file_stem(artist, title).unwrap());
            let hints = FileHints::new(Path::new(&name), None, None);
            assert!(hints.agrees_with(title), "{name}");
            if !artist.is_empty() {
                assert!(!hints.agrees_with("Night Walker (Linne Theme)"), "{name}");
            }
        }
    }

    #[test]
    fn a_file_is_renamed_where_it_is_with_its_extension() {
        let directory = scratch_directory("rename-file");
        let path = directory.join("track01.FLAC");
        std::fs::write(&path, "audio").unwrap();

        let new_path = rename_after_song(&path, "Artist", "Title").unwrap();

        assert_eq!(new_path, Some(directory.join("Artist - Title.FLAC")));
        assert!(!path.exists());
        assert_eq!(std::fs::read(new_path.unwrap()).unwrap(), b"audio");
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_file_that_has_the_name_of_its_song_is_left_alone() {
        let directory = scratch_directory("rename-same");
        let path = directory.join("Artist - Title.mp3");
        std::fs::write(&path, "audio").unwrap();

        assert_eq!(rename_after_song(&path, "Artist", "Title").unwrap(), None);
        assert!(path.exists());

        // A song without a title is an error, and the file keeps its name
        assert!(rename_after_song(&path, "Artist", "").is_err());
        assert!(path.exists());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn another_file_is_never_replaced() {
        let directory = scratch_directory("rename-taken");
        let first = directory.join("Artist - Title.mp3");
        std::fs::write(&first, "first").unwrap();
        let second = directory.join("a.mp3");
        std::fs::write(&second, "second").unwrap();
        let third = directory.join("b.mp3");
        std::fs::write(&third, "third").unwrap();

        let second = rename_after_song(&second, "Artist", "Title")
            .unwrap()
            .unwrap();
        let third = rename_after_song(&third, "Artist", "Title")
            .unwrap()
            .unwrap();

        assert_eq!(second, directory.join("Artist - Title (2).mp3"));
        assert_eq!(third, directory.join("Artist - Title (3).mp3"));
        assert_eq!(std::fs::read(&first).unwrap(), b"first");
        assert_eq!(std::fs::read(&second).unwrap(), b"second");
        assert_eq!(std::fs::read(&third).unwrap(), b"third");

        // A file that got a number keeps it while the name is taken
        assert_eq!(rename_after_song(&second, "Artist", "Title").unwrap(), None);
        // A file of another format doesn't take the name
        let other_format = directory.join("c.flac");
        std::fs::write(&other_format, "flac").unwrap();
        assert_eq!(
            rename_after_song(&other_format, "Artist", "Title").unwrap(),
            Some(directory.join("Artist - Title.flac"))
        );
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_name_in_another_case_is_given_the_case_of_the_song() {
        let directory = scratch_directory("rename-case");
        let path = directory.join("artist - title.mp3");
        std::fs::write(&path, "audio").unwrap();

        let new_path = rename_after_song(&path, "Artist", "Title")
            .unwrap()
            .unwrap();

        assert_eq!(new_path, directory.join("Artist - Title.mp3"));
        let names: Vec<String> = std::fs::read_dir(&directory)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["Artist - Title.mp3"]);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_file_without_extension_gets_a_name_without_dots_at_its_end() {
        let directory = scratch_directory("rename-no-extension");
        let path = directory.join("audio");
        std::fs::write(&path, "audio").unwrap();

        assert_eq!(
            rename_after_song(&path, "Artist", "Etc...").unwrap(),
            Some(directory.join("Artist - Etc"))
        );
        std::fs::remove_dir_all(directory).unwrap();
    }
}
