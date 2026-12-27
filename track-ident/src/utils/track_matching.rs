//! Compare the names of songs and artists as different services, tags and
//! file names write them, to tell whether they are about the same song.

use std::path::Path;

/// Words that a file name or a title is made of when it tells nothing about
/// the song, as in `Track 01` or `audio_2`
const UNINFORMATIVE_WORDS: &[&str] = &[
    "track",
    "audio",
    "untitled",
    "unknown",
    "recording",
    "record",
    "file",
    "new",
    "song",
    "sound",
    "download",
    "output",
    "export",
    "copy",
    "titel",
    "piste",
    "pista",
    "titre",
];

/// Words that tell which version of a song a recording is, as in
/// `Title (Extended Mix)` or `Title [2011 Remaster]`
const VERSION_WORDS: &[&str] = &[
    "extended",
    "mix",
    "remix",
    "edit",
    "version",
    "dub",
    "instrumental",
    "acapella",
    "cappella",
    "live",
    "remaster",
    "remastered",
    "vip",
    "bootleg",
    "rework",
    "reprise",
    "acoustic",
    "demo",
    "mashup",
    "cut",
    "remake",
    "refix",
    "unplugged",
    "mono",
    "stereo",
    "clean",
    "explicit",
];

/// The words that end the name of a version when it is written after the
/// title without parentheses, as in `Artist - Title - Extended Mix`
const VERSION_NOUNS: &[&str] = &[
    "mix",
    "remix",
    "edit",
    "version",
    "dub",
    "cut",
    "instrumental",
    "acapella",
    "remaster",
    "remastered",
    "rework",
    "bootleg",
    "mashup",
];

/// Words of the name of a version that don't tell it from another one:
/// `Extended Mix` and `Extended Version` are the same version
const GENERIC_VERSION_WORDS: &[&str] = &["mix", "version", "edit", "cut", "the", "a"];

/// The words of TEXT, in lowercase and without accents, with digits apart
/// from letters: `Track01 (Rémix)` gives `track`, `01` and `remix`
pub fn words(text: &str) -> Vec<String> {
    let mut words: Vec<String> = vec![];
    let mut word = String::new();
    let mut word_is_number = false;

    for character in text
        .chars()
        .flat_map(char::to_lowercase)
        .map(without_accent)
    {
        let is_digit = character.is_numeric();
        if !word.is_empty() && (!character.is_alphanumeric() || is_digit != word_is_number) {
            words.push(std::mem::take(&mut word));
        }
        if character.is_alphanumeric() {
            word_is_number = is_digit;
            word.push(character);
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}

/// The letter that CHARACTER, a lowercase one, is an accented form of, for
/// the letters of Western and Central European languages
fn without_accent(character: char) -> char {
    match character {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'č' | 'ĉ' | 'ċ' => 'c',
        'ď' | 'đ' => 'd',
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => 'e',
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => 'g',
        'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => 'i',
        'ł' | 'ĺ' | 'ļ' | 'ľ' => 'l',
        'ñ' | 'ń' | 'ņ' | 'ň' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => 'o',
        'ŕ' | 'ŗ' | 'ř' => 'r',
        'ś' | 'ŝ' | 'ş' | 'š' => 's',
        'ţ' | 'ť' | 'ŧ' => 't',
        'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => 'u',
        'ý' | 'ÿ' | 'ŷ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        other => other,
    }
}

/// TITLE without what follows the name of the song itself: the parts in
/// parentheses or brackets (`(feat. Someone)`, `[Extended Mix]`) and the
/// artists that are featured. This is TITLE as it is when nothing else
/// would be left.
pub fn core_title(title: &str) -> String {
    let mut core = String::new();
    let mut depth = 0u32;
    for character in title.chars() {
        match character {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            _ if depth == 0 => core.push(character),
            _ => {}
        }
    }

    // "Title feat. Someone", "Title ft Someone"
    let lowercase = core.to_lowercase();
    for marker in [" feat. ", " feat ", " ft. ", " ft ", " featuring "] {
        if let Some(position) = lowercase.find(marker)
            && core.is_char_boundary(position)
        {
            core.truncate(position);
            break;
        }
    }

    if words(&core).is_empty() {
        title.to_string()
    } else {
        core.trim().to_string()
    }
}

/// The versions that TEXT names in parentheses or brackets, as they are
/// written: `Extended Mix` for `Title [Extended Mix] (feat. Someone)`
pub fn versions_in(text: &str) -> Vec<String> {
    let mut versions = vec![];
    let mut part = String::new();
    let mut depth = 0u32;

    for character in text.chars() {
        match character {
            '(' | '[' | '{' => {
                if depth > 0 {
                    part.push(character);
                }
                depth += 1;
            }
            ')' | ']' | '}' if depth > 0 => {
                depth -= 1;
                if depth > 0 {
                    part.push(character);
                } else {
                    let part = std::mem::take(&mut part);
                    if is_version(&part) {
                        versions.push(part.trim().to_string());
                    }
                }
            }
            _ if depth > 0 => part.push(character),
            _ => {}
        }
    }
    versions
}

fn is_version(text: &str) -> bool {
    words(text)
        .iter()
        .any(|word| VERSION_WORDS.contains(&word.as_str()))
}

/// Whether the words of a title, KNOWN_WORDS, tell VERSION already:
/// `Title (Extended Version)` tells `Extended Mix`
fn is_version_told(version: &str, known_words: &[String]) -> bool {
    let version_words = words(version);
    let mut telling_words: Vec<&String> = version_words
        .iter()
        .filter(|word| !GENERIC_VERSION_WORDS.contains(&word.as_str()))
        .collect();
    if telling_words.is_empty() {
        telling_words = version_words.iter().collect();
    }
    telling_words.iter().all(|word| known_words.contains(word))
}

/// How alike two names are, from 0 (nothing in common) to 1 (the same words).
/// The order of the words, their case, their accents and the punctuation
/// don't count, and a few different letters only lower the result a little.
pub fn similarity(first: &str, second: &str) -> f64 {
    let first_words = words(first);
    let second_words = words(second);
    if first_words.is_empty() || second_words.is_empty() {
        return 0.0;
    }

    let common = first_words
        .iter()
        .filter(|word| second_words.contains(word))
        .count();
    let shared_words = common as f64 / first_words.len().max(second_words.len()) as f64;

    let first_text: Vec<char> = first_words.join(" ").chars().collect();
    let second_text: Vec<char> = second_words.join(" ").chars().collect();
    let longest = first_text.len().max(second_text.len());
    let same_letters = 1.0 - edit_distance(&first_text, &second_text) as f64 / longest as f64;

    shared_words.max(same_letters)
}

/// The number of characters to insert, remove or replace to turn FIRST into
/// SECOND (the Levenshtein distance)
fn edit_distance(first: &[char], second: &[char]) -> usize {
    let mut previous: Vec<usize> = (0..=second.len()).collect();

    for (first_index, first_character) in first.iter().enumerate() {
        let mut current = vec![first_index + 1];
        for (second_index, second_character) in second.iter().enumerate() {
            let replaced =
                previous[second_index] + usize::from(first_character != second_character);
            let inserted = current[second_index] + 1;
            let removed = previous[second_index + 1] + 1;
            current.push(replaced.min(inserted).min(removed));
        }
        previous = current;
    }
    previous[second.len()]
}

/// Whether TEXT says something about a song, unlike `Track 3` or `audio`
pub fn is_informative(text: &str) -> bool {
    words(text).iter().any(|word| {
        word.chars().count() >= 2
            && word.chars().all(char::is_alphabetic)
            && !UNINFORMATIVE_WORDS.contains(&word.as_str())
    })
}

/// Whether NAME, the name of a song or of an artist, is the one that TEXT
/// gives or is part of it: `Funk Star` is in `Some Artist - Funk Star [Mix]`
fn is_named_in(name: &str, text: &str) -> bool {
    let name_words = words(name);
    let text_words = words(text);
    if name_words.is_empty() || text_words.is_empty() {
        return false;
    }

    // The words of the name, in a row. A name of one short word is found in
    // too many texts to count unless it is the whole of it.
    let is_part = name_words.concat().chars().count() >= 4
        && text_words
            .windows(name_words.len())
            .any(|window| window == name_words);

    is_part || similarity(name, text) >= 0.8
}

/// What a file tells about its song before it is recognized: its tags, when
/// it has some, and its name
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FileHints {
    pub title_tag: Option<String>,
    pub artist_tag: Option<String>,
    /// The name of the file without its extension, the identifiers and the
    /// track number that it may hold, cut where it has ` - `: the name of
    /// `01 - Artist - Title [1234567].flac` gives `Artist` and `Title`
    pub name_parts: Vec<String>,
    /// The same parts of the name, with those that tell nothing alone: the
    /// title of `Artist - 1979.flac` is one of them
    all_name_parts: Vec<String>,
    /// The name of the file without its extension and its identifiers
    name: String,
}

impl FileHints {
    pub fn new(path: &Path, title_tag: Option<String>, artist_tag: Option<String>) -> Self {
        let name = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();

        let keep = |text: Option<String>| text.filter(|text| is_informative(text));

        let name = without_identifiers(&name.replace('_', " "));
        let all_name_parts = name_parts(&name);
        FileHints {
            title_tag: keep(title_tag),
            artist_tag: keep(artist_tag),
            // A part that only tells a version, as in `track01 (Extended
            // Mix)`, doesn't tell which song the file is
            name_parts: all_name_parts
                .iter()
                .filter(|part| is_informative(&core_title(part)))
                .cloned()
                .collect(),
            all_name_parts,
            name,
        }
    }

    /// Whether the file tells anything that a song can be checked against
    pub fn is_informative(&self) -> bool {
        self.title_tag.is_some() || !self.name_parts.is_empty()
    }

    /// Whether a song called TITLE can be the one of the file: its title is
    /// found in the name of the file or, when the name tells nothing, is
    /// the one of its tags. This is true as well when the file tells nothing
    /// to check the song against.
    ///
    /// The name counts before the tags, as the tags may be those that an
    /// earlier recognition wrote, which a wrong one would then confirm.
    pub fn agrees_with(&self, title: &str) -> bool {
        if !self.is_informative() {
            return true;
        }
        // A name that tells something is compared in all its parts: the
        // title may be the part that tells nothing alone, as in
        // `Artist - 1979.flac`
        let mut texts: Vec<String> = vec![];
        if self.name_parts.is_empty() {
            texts.extend(self.title_tag.clone());
        } else {
            texts.extend(self.all_name_parts.iter().cloned());
            if self.all_name_parts.len() > 1 {
                texts.push(self.all_name_parts.join(" "));
            }
        }
        let core = core_title(title);

        // Either name may be the longer one: "Title" is found in the file
        // "Artist - Title", and the file "Title" in the song "Title - Radio Edit"
        texts.iter().any(|text| {
            let text_core = core_title(text);
            is_named_in(&core, text)
                || is_named_in(&core, &text_core)
                || is_named_in(&text_core, &core)
        })
    }

    /// The titles, each with an artist when the file tells one, that the
    /// song of the file can be looked for under, the likeliest first. They
    /// come from the name of the file or, when it tells nothing, from its
    /// tags.
    pub fn searches(&self) -> Vec<(String, Option<String>)> {
        let own = |text: &str| text.to_string();

        match self.name_parts.as_slice() {
            [] => match &self.title_tag {
                Some(title) => vec![(own(title), self.artist_tag.clone())],
                None => vec![],
            },
            // The artist of the tags helps to tell the song from others of
            // the same title, but may be wrong like the rest of the tags
            [title] => match &self.artist_tag {
                Some(artist) => vec![(own(title), Some(own(artist))), (own(title), None)],
                None => vec![(own(title), None)],
            },
            // "Artist - Title", or "Artist - Album - Title"
            [artist, .., title] => vec![(own(title), Some(own(artist)))],
        }
    }

    /// The versions that the file tells and that TITLE, the title of the
    /// song that was found for it, doesn't: `Extended Mix` for a file called
    /// `Artist - Title [Extended Mix].flac` whose song is `Title`. They come
    /// from the name of the file and from the title of its tags, when these
    /// are about that song.
    pub fn versions_missing_from(&self, title: &str) -> Vec<String> {
        let mut versions = vec![];

        if self.agrees_with(title) {
            versions.extend(versions_in(&self.name));

            // "Artist - Title - Extended Mix"
            if let [_, _, .., last] = self.all_name_parts.as_slice() {
                let last_words = words(last);
                let ends_as_version = last_words
                    .last()
                    .is_some_and(|word| VERSION_NOUNS.contains(&word.as_str()));
                if ends_as_version && last_words.len() <= 4 && !last.contains(['(', '[']) {
                    versions.push(last.clone());
                }
            }
        }
        if let Some(title_tag) = &self.title_tag
            && similarity(&core_title(title_tag), &core_title(title)) >= 0.85
        {
            versions.extend(versions_in(title_tag));
        }

        let mut known_words = words(title);
        versions.retain(|version| {
            if is_version_told(version, &known_words) {
                return false;
            }
            known_words.extend(words(version));
            true
        });
        versions
    }

    /// The title that the file gives to its song, to tell the user what a
    /// song was compared with
    pub fn title(&self) -> Option<&str> {
        self.name_parts
            .last()
            .map(String::as_str)
            .or(self.title_tag.as_deref())
    }
}

/// The parts of the name of a file, whether they tell something or not: see
/// `FileHints::name_parts`
fn name_parts(name: &str) -> Vec<String> {
    let mut parts: Vec<String> = name
        .replace(" – ", " - ")
        .replace(" — ", " - ")
        .split(" - ")
        .map(|part| part.trim().to_string())
        .filter(|part| !part.is_empty())
        .collect();

    // A track number before the name: "01 Title", "01. Title", "1-02 Title",
    // but not the number that starts "2Pac"
    if let Some(first) = parts.first_mut() {
        let rest = first.trim_start_matches(|character: char| {
            character.is_ascii_digit() || matches!(character, '.' | '-' | ' ')
        });
        let number = &first[..first.len() - rest.len()];
        if number.ends_with(['.', '-', ' ']) && is_informative(rest) {
            *first = rest.to_string();
        }
    }

    parts
}

/// NAME without the parts in brackets or parentheses that are the identifier
/// of a download rather than words, such as `[2294576225]` or
/// `[dQw4w9WgXcQ]`
fn without_identifiers(name: &str) -> String {
    let mut result = String::new();
    let mut rest = name;

    while let Some(start) = rest.find(['[', '(']) {
        let closing = if rest[start..].starts_with('[') {
            ']'
        } else {
            ')'
        };
        let Some(length) = rest[start..].find(closing) else {
            break;
        };
        let inside = &rest[start + 1..start + length];

        result.push_str(&rest[..start]);
        if !is_identifier(inside) {
            result.push_str(&rest[start..=start + length]);
        }
        rest = &rest[start + length + 1..];
    }
    result.push_str(rest);
    result
}

fn is_identifier(text: &str) -> bool {
    let is_number = text.len() >= 4 && text.bytes().all(|byte| byte.is_ascii_digit());

    // The identifier of a video: 11 letters, digits, `-` and `_`, which a
    // word of 11 letters is told from by its digits or its mix of cases
    let is_video_id = text.len() == 11
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        && (text.bytes().any(|byte| byte.is_ascii_digit())
            || (text.bytes().any(|byte| byte.is_ascii_uppercase())
                && text[1..].bytes().any(|byte| byte.is_ascii_lowercase())
                && text[1..].bytes().any(|byte| byte.is_ascii_uppercase())));

    is_number || is_video_id
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hints(file_name: &str, title_tag: Option<&str>, artist_tag: Option<&str>) -> FileHints {
        FileHints::new(
            Path::new(file_name),
            title_tag.map(str::to_string),
            artist_tag.map(str::to_string),
        )
    }

    #[test]
    fn words_are_compared_without_case_accents_or_punctuation() {
        assert_eq!(words("Track01 (Rémix)"), ["track", "01", "remix"]);
        assert_eq!(words("  Beyoncé — Déjà Vu!  "), ["beyonce", "deja", "vu"]);
        assert_eq!(words("!!!"), Vec::<String>::new());
        // Scripts that have no case or accents are kept as they are
        assert_eq!(words("夜に駆ける"), ["夜に駆ける"]);
    }

    #[test]
    fn the_core_of_a_title_leaves_out_versions_and_featured_artists() {
        assert_eq!(core_title("Funk Star [Extended Mix]"), "Funk Star");
        assert_eq!(
            core_title("Stupeflip vite !!! (feat. Cadillac)"),
            "Stupeflip vite !!!"
        );
        assert_eq!(core_title("Night Walker (Linne Theme)"), "Night Walker");
        assert_eq!(core_title("Title feat. Someone"), "Title");
        assert_eq!(core_title("Title ft Someone & Other"), "Title");
        // A title that is nothing but a part in parentheses is kept
        assert_eq!(core_title("(Untitled)"), "(Untitled)");
        assert_eq!(core_title("Lefty"), "Lefty");
    }

    #[test]
    fn similar_names_are_told_from_different_ones() {
        assert_eq!(similarity("Around the World", "around the world"), 1.0);
        assert_eq!(similarity("Simon & Garfunkel", "Garfunkel, Simon"), 1.0);
        assert!(similarity("Stupeflip vite !!!", "Stupeflip Vite") >= 0.99);
        assert!(similarity("Beyoncé", "Beyonce") >= 0.99);
        assert!(similarity("Daft Punk", "Daft Pank") > 0.8);
        assert!(similarity("Funk Star", "Night Walker") < 0.3);
        assert!(similarity("One", "Two") < 0.5);
        assert_eq!(similarity("", "Title"), 0.0);
        assert_eq!(similarity("!!!", "Title"), 0.0);
    }

    #[test]
    fn names_that_tell_nothing_are_not_hints() {
        assert!(!is_informative("track01"));
        assert!(!is_informative("Track 3"));
        assert!(!is_informative("audio_2"));
        assert!(!is_informative("0042"));
        assert!(!is_informative("a"));
        assert!(!is_informative("download (2)"));
        assert!(is_informative("Funk Star"));
        assert!(is_informative("夜に駆ける"));

        assert!(!hints("track01.wav", None, None).is_informative());
        assert!(!hints("sub/track07.aiff", Some("Track 7"), None).is_informative());
        assert!(hints("track01.wav", Some("Real Title"), None).is_informative());
    }

    #[test]
    fn the_name_of_a_file_is_cut_into_its_parts() {
        assert_eq!(
            hints("Funk Star [Extended Mix] [2294576225].flac", None, None).name_parts,
            ["Funk Star [Extended Mix]"]
        );
        assert_eq!(
            hints("01 - Daft Punk - Around the World.mp3", None, None).name_parts,
            ["Daft Punk", "Around the World"]
        );
        assert_eq!(
            hints("03. Some_Title.mp3", None, None).name_parts,
            ["Some Title"]
        );
        assert_eq!(
            hints(
                "Artist - Title (Official Video) [dQw4w9WgXcQ].opus",
                None,
                None
            )
            .name_parts,
            ["Artist", "Title (Official Video)"]
        );
        // A word of 11 letters is not the identifier of a video
        assert_eq!(
            hints("Title [Remastered].flac", None, None).name_parts,
            ["Title [Remastered]"]
        );
        // A name that starts with a number that is part of it
        assert_eq!(
            hints("99 Luftballons.mp3", None, None).name_parts,
            ["Luftballons"]
        );
        assert_eq!(
            hints("1979.mp3", None, None).name_parts,
            Vec::<String>::new()
        );
        assert_eq!(
            hints("2Pac - Changes.mp3", None, None).name_parts,
            ["2Pac", "Changes"]
        );
    }

    #[test]
    fn a_song_that_the_file_names_agrees_with_it() {
        let named = hints("Funk Star [Extended Mix] [2294576225].flac", None, None);
        assert!(named.agrees_with("Funk Star"));
        assert!(named.agrees_with("Funk Star (Extended Mix)"));
        assert!(named.agrees_with("funk star - radio edit"));
        assert!(!named.agrees_with("Night Walker (Linne Theme)"));

        let with_artist = hints("01 - Daft Punk - Around the World.mp3", None, None);
        assert!(with_artist.agrees_with("Around the World"));
        assert!(with_artist.agrees_with("Around The World (Radio Edit)"));
        assert!(!with_artist.agrees_with("Da Funk"));

        // The number that was taken for the one of the track is in the title
        assert!(hints("99 Luftballons.mp3", None, None).agrees_with("99 Luftballons"));

        // A title that tells nothing alone is still the title
        let number = hints("The Smashing Pumpkins - 1979.mp3", None, None);
        assert_eq!(number.name_parts, ["The Smashing Pumpkins"]);
        assert!(number.agrees_with("1979"));
        assert!(number.agrees_with("1979 (Remastered)"));
        assert!(!number.agrees_with("Tonight, Tonight"));
        assert!(hints("Prince - 7.mp3", None, None).agrees_with("7"));
        assert!(!hints("Prince - 7.mp3", None, None).agrees_with("Kiss"));

        // A few different letters are not another song
        assert!(
            hints("Stupeflip Vite.mp3", None, None)
                .agrees_with("Stupeflip vite !!! (feat. Cadillac)")
        );
    }

    #[test]
    fn the_tags_of_the_file_count_when_its_name_tells_nothing() {
        let tagged = hints(
            "download_42.mp3",
            Some("Around the World"),
            Some("Daft Punk"),
        );
        assert!(tagged.agrees_with("Around the World"));
        assert!(!tagged.agrees_with("Da Funk"));
        assert_eq!(tagged.title(), Some("Around the World"));
    }

    #[test]
    fn the_name_of_the_file_counts_before_its_tags() {
        // The tags that a wrong recognition wrote don't confirm it
        let mistagged = hints(
            "Funk Star [Extended Mix] [2294576225].flac",
            Some("Night Walker (Linne Theme)"),
            Some("Raito"),
        );
        assert!(!mistagged.agrees_with("Night Walker (Linne Theme)"));
        assert!(mistagged.agrees_with("Funk Star"));
        assert_eq!(mistagged.title(), Some("Funk Star [Extended Mix]"));
    }

    #[test]
    fn versions_are_the_parts_in_brackets_that_name_one() {
        assert_eq!(
            versions_in("Funk Star [Extended Mix] [2294576225]"),
            ["Extended Mix"]
        );
        assert_eq!(
            versions_in("Title (feat. Someone) [Other (UK) Remix] (2011 Remaster)"),
            ["Other (UK) Remix", "2011 Remaster"]
        );
        assert_eq!(versions_in("Title (extended)"), ["extended"]);
        assert_eq!(
            versions_in("Title (Official Video) (Lyrics) [HQ]"),
            Vec::<String>::new()
        );
        assert_eq!(versions_in("Extended Mix"), Vec::<String>::new());
        assert_eq!(versions_in("Title (Live"), Vec::<String>::new());
    }

    #[test]
    fn the_version_that_a_file_tells_is_kept_for_its_new_name() {
        let named = hints("Funk Star [Extended Mix] [2294576225].flac", None, None);
        assert_eq!(named.versions_missing_from("Funk Star"), ["Extended Mix"]);
        // The title tells it already, in these words or in others
        for title in [
            "Funk Star (Extended Mix)",
            "Funk Star [Extended Version]",
            "Funk Star - Extended",
        ] {
            assert_eq!(named.versions_missing_from(title), Vec::<String>::new());
        }
        // Another version than the one of the title
        assert_eq!(
            named.versions_missing_from("Funk Star (Radio Edit)"),
            ["Extended Mix"]
        );
        // Another song: its version is not the one of the file
        assert_eq!(
            named.versions_missing_from("Night Walker (Linne Theme)"),
            Vec::<String>::new()
        );

        // Without brackets, after the artist and the title
        assert_eq!(
            hints("Someone - Funk Star - Extended Mix.flac", None, None)
                .versions_missing_from("Funk Star"),
            ["Extended Mix"]
        );
        assert_eq!(
            hints("Oasis - Definitely Maybe - Live Forever.flac", None, None)
                .versions_missing_from("Live Forever"),
            Vec::<String>::new()
        );

        // From the title of the tags, and only once
        assert_eq!(
            hints("track01.flac", Some("Funk Star (extended)"), None)
                .versions_missing_from("Funk Star"),
            ["extended"]
        );
        assert_eq!(
            hints(
                "Funk Star (Extended Mix) (Remastered).flac",
                Some("Funk Star [Extended]"),
                None
            )
            .versions_missing_from("Funk Star"),
            ["Extended Mix", "Remastered"]
        );
        assert_eq!(
            hints("Funk Star.flac", Some("Other Song (Live)"), None)
                .versions_missing_from("Funk Star"),
            Vec::<String>::new()
        );

        // A name that tells a version and nothing else is about any song
        let numbered = hints("track01 (Extended Mix).flac", None, None);
        assert!(!numbered.is_informative());
        assert_eq!(
            numbered.versions_missing_from("Funk Star"),
            ["Extended Mix"]
        );
    }

    #[test]
    fn a_file_that_tells_nothing_agrees_with_any_song() {
        assert!(hints("track01.wav", None, None).agrees_with("Anything"));
        assert!(hints("audio.mp3", Some("Track 1"), None).agrees_with("Anything"));
    }

    #[test]
    fn a_short_title_is_not_found_inside_longer_names() {
        // "One" is in the name of the file, but not as its title
        assert!(!hints("One More Time.mp3", None, None).agrees_with("One"));
        assert!(hints("One.mp3", None, None).agrees_with("One"));
    }

    #[test]
    fn the_file_is_searched_for_under_what_it_tells() {
        assert_eq!(
            hints("Funk Star [Extended Mix] [2294576225].flac", None, None).searches(),
            [("Funk Star [Extended Mix]".to_string(), None)]
        );
        assert_eq!(
            hints("Daft Punk - Around the World.mp3", None, None).searches(),
            [(
                "Around the World".to_string(),
                Some("Daft Punk".to_string())
            )]
        );
        assert_eq!(
            hints("download.mp3", Some("Title"), Some("Artist")).searches(),
            [("Title".to_string(), Some("Artist".to_string()))]
        );
        // The name before the tags, with and without the artist of the tags
        assert_eq!(
            hints("Other Name.mp3", Some("Title"), Some("Artist")).searches(),
            [
                ("Other Name".to_string(), Some("Artist".to_string())),
                ("Other Name".to_string(), None),
            ]
        );
        assert_eq!(hints("track01.wav", None, None).searches(), []);
    }
}
