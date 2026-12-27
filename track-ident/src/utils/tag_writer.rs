//! Read and write the tags (title, artist, cover art...) of audio files.

use gettextrs::gettext;
use lofty::config::WriteOptions;
use lofty::file::{AudioFile, TaggedFile, TaggedFileExt};
use lofty::picture::{Picture, PictureType};
use lofty::probe::Probe;
use lofty::tag::items::Timestamp;
use lofty::tag::{Accessor, ItemKey, Tag};
use log::debug;
use std::borrow::Cow;
use std::error::Error;
use std::path::Path;
use std::time::Duration;

/// The extensions of the audio files that are picked from a directory to be
/// tagged. Videos are left out, even though the tags of some can be written.
pub const TAGGABLE_EXTENSIONS: &[&str] = &[
    "mp3", "flac", "m4a", "m4b", "ogg", "oga", "opus", "wav", "aiff", "aif", "aac", "ape", "wv",
    "mpc", "spx",
];

/// What is written to the tags of a recognized file
#[derive(Clone, Default, PartialEq)]
pub struct TrackTags {
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    /// The artist of the album, when the album is known
    pub album_artist: Option<String>,
    /// The year of the release, as Shazam gives it
    pub year: Option<String>,
    pub genre: Option<String>,
    /// The position of the song on its album, and how many songs the disc
    /// that it is on has
    pub track_number: Option<u32>,
    pub track_total: Option<u32>,
    pub disc_number: Option<u32>,
    /// The identifier of the recording (International Standard Recording
    /// Code), such as `FR0Z21000064`
    pub isrc: Option<String>,
    /// A JPEG or PNG image
    pub cover: Option<Vec<u8>>,
    /// The service that this comes from, such as `MusicBrainz`. This is told
    /// to the user, and is not written to the file.
    pub source: String,
}

// Written by hand so that the cover is logged as its size: its bytes would
// make a line of more than a megabyte
impl std::fmt::Debug for TrackTags {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TrackTags")
            .field("title", &self.title)
            .field("artist", &self.artist)
            .field("album", &self.album)
            .field("album_artist", &self.album_artist)
            .field("year", &self.year)
            .field("genre", &self.genre)
            .field("track_number", &self.track_number)
            .field("track_total", &self.track_total)
            .field("disc_number", &self.disc_number)
            .field("isrc", &self.isrc)
            .field(
                "cover",
                &self
                    .cover
                    .as_ref()
                    .map(|cover| format!("<{} bytes>", cover.len())),
            )
            .field("source", &self.source)
            .finish()
    }
}

/// What a file tells about its song before it is recognized
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FileInfo {
    pub title: Option<String>,
    pub artist: Option<String>,
    /// How long the audio is, when the file tells it
    pub duration: Option<Duration>,
}

impl FileInfo {
    pub fn has_title_and_artist(&self) -> bool {
        self.title.is_some() && self.artist.is_some()
    }
}

/// The title and the artist that the tags of the file at PATH give, and the
/// duration of its audio. This is an error when the file can't be read as an
/// audio file whose tags can be written, so that it can be told before
/// recognizing the file.
pub fn read_info(path: &Path) -> Result<FileInfo, Box<dyn Error>> {
    let tagged_file = read_file(path)?;

    // The primary tag first, then the others
    let tags = || {
        tagged_file
            .primary_tag()
            .into_iter()
            .chain(tagged_file.tags())
    };
    let filled = |value: Option<Cow<'_, str>>| {
        value
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    };

    let duration = tagged_file.properties().duration();
    Ok(FileInfo {
        title: tags().find_map(|tag| filled(tag.title())),
        artist: tags().find_map(|tag| filled(tag.artist())),
        duration: (!duration.is_zero()).then_some(duration),
    })
}

/// Whether DATA is an image that can be embedded as a cover, rather than, for
/// example, the page of an HTTP error
pub fn is_supported_cover(data: &[u8]) -> bool {
    Picture::from_reader(&mut &data[..]).is_ok()
}

/// Write NEW_TAGS to the file at PATH. The tags that Shazam doesn't know
/// (the track number, the lyrics...) are kept as they are.
///
/// With KEEP_EXISTING, the tags that the file has already are kept too, and
/// only those that it misses are written.
pub fn write_tags(
    path: &Path,
    new_tags: &TrackTags,
    keep_existing: bool,
) -> Result<(), Box<dyn Error>> {
    let mut tagged_file = read_file(path)?;

    let primary_tag_type = tagged_file.primary_tag_type();
    if tagged_file.tag(primary_tag_type).is_none() {
        tagged_file.insert_tag(Tag::new(primary_tag_type));
    }

    let mut changed = false;

    // A file may have several tags, such as ID3v1 and ID3v2 for a MP3 file.
    // The text is written to each of them, so that they don't disagree.

    let tag_types: Vec<_> = tagged_file.tag_types().collect();
    for tag_type in tag_types {
        if !tagged_file.tag_support(tag_type).is_writable() {
            continue;
        }
        let tag = tagged_file.tag_mut(tag_type).unwrap();
        changed |= write_text(tag, new_tags, keep_existing);

        if tag_type == primary_tag_type
            && let Some(cover) = &new_tags.cover
        {
            changed |= write_cover(tag, cover, keep_existing)?;
        }
    }

    if !changed {
        debug!("{} has these tags already", path.display());
        return Ok(());
    }

    // ID3v2.3 rather than Lofty's default of ID3v2.4, which the Windows
    // file explorer and a number of hardware players don't read
    let write_options = WriteOptions::new().use_id3v23(true);
    tagged_file.save_to_path(path, write_options)?;
    Ok(())
}

fn read_file(path: &Path) -> Result<TaggedFile, Box<dyn Error>> {
    // The format is told from the contents of the file, or from its
    // extension when they don't tell
    let tagged_file = Probe::open(path)?.guess_file_type()?.read()?;

    if !tagged_file
        .tag_support(tagged_file.primary_tag_type())
        .is_writable()
    {
        return Err(gettext("Tags can't be written to this file format").into());
    }
    Ok(tagged_file)
}

fn is_filled(value: Option<Cow<'_, str>>) -> bool {
    value.is_some_and(|value| !value.trim().is_empty())
}

/// Set the text of TAG from NEW_TAGS, and return whether it changed
fn write_text(tag: &mut Tag, new_tags: &TrackTags, keep_existing: bool) -> bool {
    let mut changed = false;

    // Whether the new value of a tag replaces the one that it has
    let replaces = |current: Option<Cow<'_, str>>, new: &str| {
        if keep_existing && is_filled(current.clone()) {
            return false;
        }
        current.as_deref() != Some(new)
    };

    if replaces(tag.title(), &new_tags.title) {
        tag.set_title(new_tags.title.clone());
        changed = true;
    }
    if replaces(tag.artist(), &new_tags.artist) {
        tag.set_artist(new_tags.artist.clone());
        changed = true;
    }
    if let Some(album) = &new_tags.album
        && replaces(tag.album(), album)
    {
        tag.set_album(album.clone());
        changed = true;
    }
    if let Some(genre) = &new_tags.genre
        && replaces(tag.genre(), genre)
    {
        tag.set_genre(genre.clone());
        changed = true;
    }

    // The tags that have no accessor of their own. A kind of tag that can't
    // hold one of them is left as it is.
    for (key, new) in [
        (ItemKey::AlbumArtist, &new_tags.album_artist),
        (ItemKey::Isrc, &new_tags.isrc),
    ] {
        if let Some(new) = new
            && replaces(tag.get_string(key).map(Cow::Borrowed), new)
        {
            changed |= tag.insert_text(key, new.clone());
        }
    }

    // Whether the new value of a number replaces the one that the tag has
    let replaces_number = |current: Option<u32>, new: Option<u32>| {
        new.is_some() && current != new && !(keep_existing && current.is_some())
    };

    if replaces_number(tag.track(), new_tags.track_number) {
        tag.set_track(new_tags.track_number.unwrap());
        changed = true;
    }
    if replaces_number(tag.track_total(), new_tags.track_total) {
        tag.set_track_total(new_tags.track_total.unwrap());
        changed = true;
    }
    if replaces_number(tag.disk(), new_tags.disc_number) {
        tag.set_disk(new_tags.disc_number.unwrap());
        changed = true;
    }

    // A date of the same year is kept, as it may tell the month and the day
    // too, which Shazam doesn't
    if let Some(year) = new_tags.year.as_deref().and_then(parse_year) {
        let current_year = tag.date().map(|date| date.year);
        if current_year != Some(year) && !(keep_existing && current_year.is_some()) {
            tag.set_date(Timestamp {
                year,
                ..Timestamp::default()
            });
            changed = true;
        }
    }

    changed
}

/// The year that the "Released" field of Shazam gives, such as `2014`
fn parse_year(text: &str) -> Option<u16> {
    let year: u16 = text.trim().parse().ok()?;
    (1000..=9999).contains(&year).then_some(year)
}

/// Set COVER as the front cover of TAG, and return whether it changed
fn write_cover(tag: &mut Tag, cover: &[u8], keep_existing: bool) -> Result<bool, Box<dyn Error>> {
    // The pictures that stand for the cover of the album: some software
    // writes it without telling what it is
    let current_covers: Vec<&Picture> = tag
        .pictures()
        .iter()
        .filter(|picture| {
            matches!(
                picture.pic_type(),
                PictureType::CoverFront | PictureType::Other
            )
        })
        .collect();

    if keep_existing && !current_covers.is_empty() {
        return Ok(false);
    }
    if current_covers.len() == 1 && current_covers[0].data() == cover {
        return Ok(false);
    }

    // Tells the format of the image (JPEG or PNG) from its contents
    let mut picture = Picture::from_reader(&mut &cover[..])?;
    picture.set_pic_type(PictureType::CoverFront);

    tag.remove_picture_type(PictureType::CoverFront);
    tag.remove_picture_type(PictureType::Other);
    tag.push_picture(picture);
    Ok(true)
}

/// Audio files that the tests of the tags are run on, made from scratch so
/// that no binary file has to be kept in the repository
#[cfg(test)]
pub mod test_files {
    use std::path::{Path, PathBuf};

    /// A fresh, empty directory under the system temporary directory
    pub fn scratch_directory(name: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("track-ident-test-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    /// A 3-second mono 16 kHz WAV file of two alternating tones
    pub fn write_wav(path: &Path) {
        let samples: Vec<i16> = (0..3 * 16000)
            .map(|index| {
                let frequency = if index / 4000 % 2 == 0 { 440.0 } else { 660.0 };
                let time = index as f32 / 16000.0;
                (8000.0 * (2.0 * std::f32::consts::PI * frequency * time).sin()) as i16
            })
            .collect();
        let data_size = (samples.len() * 2) as u32;

        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_size).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
        wav.extend_from_slice(&1u16.to_le_bytes()); // Mono
        wav.extend_from_slice(&16000u32.to_le_bytes());
        wav.extend_from_slice(&32000u32.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_size.to_le_bytes());
        for sample in samples {
            wav.extend_from_slice(&sample.to_le_bytes());
        }
        std::fs::write(path, wav).unwrap();
    }

    /// A MP3 file of silent frames (MPEG-1 Layer III, 128 kbit/s, 44.1 kHz)
    pub fn write_mp3(path: &Path) {
        let mut mp3 = Vec::new();
        for _ in 0..40 {
            mp3.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
            mp3.extend_from_slice(&[0; 413]);
        }
        std::fs::write(path, mp3).unwrap();
    }

    /// A FLAC file that has no audio frames, only the description of its
    /// stream (16-bit stereo, 44.1 kHz)
    pub fn write_flac(path: &Path) {
        let mut flac = Vec::new();
        flac.extend_from_slice(b"fLaC");
        // The last metadata block, of the STREAMINFO type, 34 bytes long
        flac.extend_from_slice(&[0x80, 0, 0, 34]);
        flac.extend_from_slice(&4096u16.to_be_bytes()); // Minimum block size
        flac.extend_from_slice(&4096u16.to_be_bytes()); // Maximum block size
        flac.extend_from_slice(&[0; 6]); // Minimum and maximum frame sizes
        // 20 bits of sample rate, 3 of channels - 1, 5 of bits per sample - 1
        // and 36 of total samples
        let stream: u64 = (44100 << 44) | (1 << 41) | (15 << 36);
        flac.extend_from_slice(&stream.to_be_bytes());
        flac.extend_from_slice(&[0; 16]); // MD5 of the audio
        std::fs::write(path, flac).unwrap();
    }

    /// The smallest PNG image: one transparent pixel
    pub const PNG_COVER: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    /// The start of a JPEG image, which is enough to tell that it is one
    pub const JPEG_COVER: &[u8] = &[
        0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, 0x4A, 0x46, 0x49, 0x46, 0x00, 0x01, 0x01, 0x00, 0x00,
        0x48, 0x00, 0x48, 0x00, 0x00, 0xFF, 0xD9,
    ];
}

#[cfg(test)]
mod tests {
    use super::test_files::*;
    use super::*;
    use lofty::picture::MimeType;
    use lofty::tag::{ItemKey, TagExt, TagType};
    use std::path::PathBuf;

    fn shazam_tags() -> TrackTags {
        TrackTags {
            title: "Title".to_string(),
            artist: "Artist".to_string(),
            album: Some("Album".to_string()),
            year: Some("2014".to_string()),
            genre: Some("Pop".to_string()),
            cover: Some(PNG_COVER.to_vec()),
            ..TrackTags::default()
        }
    }

    /// One untagged file of each of the formats that the tests can make
    fn untagged_files(directory_name: &str) -> Vec<PathBuf> {
        let directory = scratch_directory(directory_name);
        let wav = directory.join("song.wav");
        let mp3 = directory.join("song.mp3");
        let flac = directory.join("song.flac");
        write_wav(&wav);
        write_mp3(&mp3);
        write_flac(&flac);
        vec![wav, mp3, flac]
    }

    fn remove_directory_of(files: &[PathBuf]) {
        std::fs::remove_dir_all(files[0].parent().unwrap()).unwrap();
    }

    fn primary_tag(path: &Path) -> Tag {
        let tagged_file = read_file(path).unwrap();
        tagged_file.primary_tag().unwrap().clone()
    }

    /// Change the primary tag of the file at PATH, creating it if needed
    fn edit_primary_tag(path: &Path, edit: impl FnOnce(&mut Tag)) {
        let mut tagged_file = read_file(path).unwrap();
        let tag_type = tagged_file.primary_tag_type();
        if tagged_file.tag(tag_type).is_none() {
            tagged_file.insert_tag(Tag::new(tag_type));
        }
        edit(tagged_file.tag_mut(tag_type).unwrap());
        tagged_file.save_to_path(path, WriteOptions::new()).unwrap();
    }

    #[test]
    fn tags_and_cover_are_written_to_each_format() {
        let files = untagged_files("tags-written");
        for path in &files {
            assert!(
                !read_info(path).unwrap().has_title_and_artist(),
                "{}",
                path.display()
            );

            write_tags(path, &shazam_tags(), false).unwrap();

            let tag = primary_tag(path);
            assert_eq!(tag.title().as_deref(), Some("Title"), "{}", path.display());
            assert_eq!(tag.artist().as_deref(), Some("Artist"));
            assert_eq!(tag.album().as_deref(), Some("Album"));
            assert_eq!(tag.genre().as_deref(), Some("Pop"));
            assert_eq!(tag.date().map(|date| date.year), Some(2014));

            assert_eq!(tag.pictures().len(), 1, "{}", path.display());
            let picture = &tag.pictures()[0];
            assert_eq!(picture.pic_type(), PictureType::CoverFront);
            assert_eq!(picture.mime_type(), Some(&MimeType::Png));
            assert_eq!(picture.data(), PNG_COVER);

            assert!(read_info(path).unwrap().has_title_and_artist());
            // The audio is still there
            assert!(std::fs::metadata(path).unwrap().len() > PNG_COVER.len() as u64);
        }
        remove_directory_of(&files);
    }

    #[test]
    fn the_tags_that_shazam_does_not_know_are_kept() {
        let files = untagged_files("tags-kept");
        for path in &files {
            edit_primary_tag(path, |tag| {
                tag.set_title("Old title".to_string());
                tag.set_track(7);
                tag.set_comment("My comment".to_string());
                tag.insert_text(ItemKey::AlbumArtist, "Album artist".to_string());
            });

            write_tags(path, &shazam_tags(), false).unwrap();

            let tag = primary_tag(path);
            assert_eq!(tag.title().as_deref(), Some("Title"), "{}", path.display());
            assert_eq!(tag.track(), Some(7), "{}", path.display());
            assert_eq!(tag.comment().as_deref(), Some("My comment"));
            assert_eq!(tag.get_string(ItemKey::AlbumArtist), Some("Album artist"));
        }
        remove_directory_of(&files);
    }

    #[test]
    fn frames_that_have_no_generic_equivalent_are_kept() {
        use lofty::id3::v2::{Frame, FrameId, Id3v2Tag, UniqueFileIdentifierFrame};
        use lofty::mpeg::MpegFile;

        let files = untagged_files("frames-kept");
        let mp3 = &files[1];

        // A unique file identifier, which the generic tags can't represent
        let mut id3v2 = Id3v2Tag::new();
        id3v2.insert(Frame::UniqueFileIdentifier(UniqueFileIdentifierFrame::new(
            "http://musicbrainz.org".to_string(),
            b"identifier".to_vec(),
        )));
        id3v2.save_to_path(mp3, WriteOptions::new()).unwrap();

        write_tags(mp3, &shazam_tags(), false).unwrap();

        let mut file = std::fs::File::open(mp3).unwrap();
        let mpeg_file = MpegFile::read_from(&mut file, lofty::config::ParseOptions::new()).unwrap();
        let id3v2 = mpeg_file.id3v2().unwrap();
        assert_eq!(id3v2.title().as_deref(), Some("Title"));
        let identifier = id3v2
            .get(&FrameId::Valid(Cow::Borrowed("UFID")))
            .expect("the UFID frame was dropped");
        let Frame::UniqueFileIdentifier(identifier) = identifier else {
            panic!("{:?} is not a unique file identifier", identifier);
        };
        assert_eq!(&identifier.identifier[..], b"identifier");

        remove_directory_of(&files);
    }

    #[test]
    fn existing_tags_are_kept_when_asked_to() {
        let files = untagged_files("keep-existing");
        for path in &files {
            edit_primary_tag(path, |tag| {
                tag.set_title("My title".to_string());
                tag.set_date(Timestamp {
                    year: 1999,
                    ..Timestamp::default()
                });
                let mut picture = Picture::from_reader(&mut &JPEG_COVER[..]).unwrap();
                picture.set_pic_type(PictureType::CoverFront);
                tag.push_picture(picture);
            });

            write_tags(path, &shazam_tags(), true).unwrap();

            let tag = primary_tag(path);
            // What the file had is kept
            assert_eq!(
                tag.title().as_deref(),
                Some("My title"),
                "{}",
                path.display()
            );
            assert_eq!(tag.date().map(|date| date.year), Some(1999));
            assert_eq!(tag.pictures().len(), 1);
            assert_eq!(tag.pictures()[0].data(), JPEG_COVER);
            // What it missed is written
            assert_eq!(tag.artist().as_deref(), Some("Artist"));
            assert_eq!(tag.album().as_deref(), Some("Album"));
            assert_eq!(tag.genre().as_deref(), Some("Pop"));
        }
        remove_directory_of(&files);
    }

    #[test]
    fn the_new_cover_replaces_the_cover_but_not_the_other_pictures() {
        let files = untagged_files("cover-replaced");
        // The pictures of a MP4 file have no type, so this is told on the
        // formats that have one
        for path in &files {
            edit_primary_tag(path, |tag| {
                for picture_type in [
                    PictureType::Other,
                    PictureType::CoverFront,
                    PictureType::Artist,
                ] {
                    let mut picture = Picture::from_reader(&mut &JPEG_COVER[..]).unwrap();
                    picture.set_pic_type(picture_type);
                    // ID3v2 allows only one picture for each description
                    picture.set_description(Some(format!("{:?}", picture_type)));
                    tag.push_picture(picture);
                }
            });
            assert_eq!(primary_tag(path).pictures().len(), 3, "{}", path.display());

            write_tags(path, &shazam_tags(), false).unwrap();

            let tag = primary_tag(path);
            let mut pictures: Vec<(PictureType, &[u8])> = tag
                .pictures()
                .iter()
                .map(|picture| (picture.pic_type(), picture.data()))
                .collect();
            pictures.sort_by_key(|(picture_type, _)| picture_type.as_u8());
            assert_eq!(
                pictures,
                [
                    (PictureType::CoverFront, PNG_COVER),
                    (PictureType::Artist, JPEG_COVER)
                ],
                "{}",
                path.display()
            );
        }
        remove_directory_of(&files);
    }

    #[test]
    fn a_date_of_the_same_year_keeps_its_month_and_day() {
        let files = untagged_files("date-kept");
        let flac = &files[2];
        edit_primary_tag(flac, |tag| {
            tag.set_date(Timestamp {
                year: 2014,
                month: Some(5),
                day: Some(12),
                ..Timestamp::default()
            });
        });

        write_tags(flac, &shazam_tags(), false).unwrap();
        let date = primary_tag(flac).date().unwrap();
        assert_eq!((date.year, date.month, date.day), (2014, Some(5), Some(12)));

        // Another year replaces it
        let mut tags = shazam_tags();
        tags.year = Some("2015".to_string());
        write_tags(flac, &tags, false).unwrap();
        let date = primary_tag(flac).date().unwrap();
        assert_eq!((date.year, date.month, date.day), (2015, None, None));

        remove_directory_of(&files);
    }

    #[test]
    fn every_tag_of_a_file_gets_the_text() {
        let files = untagged_files("every-tag");
        let mp3 = &files[1];

        // A MP3 file that has an ID3v1 tag only
        let mut id3v1 = Tag::new(TagType::Id3v1);
        id3v1.set_title("Old title".to_string());
        id3v1.set_artist("Old artist".to_string());
        id3v1.save_to_path(mp3, WriteOptions::new()).unwrap();

        write_tags(mp3, &shazam_tags(), false).unwrap();

        let tagged_file = read_file(mp3).unwrap();
        for tag_type in [TagType::Id3v1, TagType::Id3v2] {
            let tag = tagged_file.tag(tag_type).unwrap();
            assert_eq!(tag.title().as_deref(), Some("Title"), "{:?}", tag_type);
            assert_eq!(tag.artist().as_deref(), Some("Artist"), "{:?}", tag_type);
            assert_eq!(tag.album().as_deref(), Some("Album"), "{:?}", tag_type);
        }
        // The cover goes to the tag that can hold one
        assert_eq!(tagged_file.tag(TagType::Id3v2).unwrap().pictures().len(), 1);

        remove_directory_of(&files);
    }

    #[test]
    fn a_file_that_has_the_tags_already_is_not_written_again() {
        let files = untagged_files("not-rewritten");
        for path in &files {
            write_tags(path, &shazam_tags(), false).unwrap();
            let tagged = std::fs::read(path).unwrap();

            // A read-only file can't be written, so this would fail
            let mut permissions = std::fs::metadata(path).unwrap().permissions();
            permissions.set_readonly(true);
            std::fs::set_permissions(path, permissions.clone()).unwrap();

            write_tags(path, &shazam_tags(), false).unwrap();
            write_tags(path, &shazam_tags(), true).unwrap();
            assert_eq!(std::fs::read(path).unwrap(), tagged, "{}", path.display());

            #[allow(clippy::permissions_set_readonly_false)]
            permissions.set_readonly(false);
            std::fs::set_permissions(path, permissions).unwrap();
        }
        remove_directory_of(&files);
    }

    #[test]
    fn what_shazam_does_not_know_is_left_as_it_is() {
        let files = untagged_files("unknown-left");
        let wav = &files[0];
        edit_primary_tag(wav, |tag| {
            tag.set_album("My album".to_string());
            tag.set_genre("My genre".to_string());
        });

        let tags = TrackTags {
            title: "Title".to_string(),
            artist: "Artist".to_string(),
            year: Some("unknown".to_string()),
            ..TrackTags::default()
        };
        write_tags(wav, &tags, false).unwrap();

        let tag = primary_tag(wav);
        assert_eq!(tag.title().as_deref(), Some("Title"));
        assert_eq!(tag.album().as_deref(), Some("My album"));
        assert_eq!(tag.genre().as_deref(), Some("My genre"));
        assert_eq!(tag.date(), None);
        assert!(tag.pictures().is_empty());

        remove_directory_of(&files);
    }

    #[test]
    fn files_that_are_not_audio_are_reported() {
        let directory = scratch_directory("not-audio");
        let text = directory.join("notes.txt");
        let fake_mp3 = directory.join("fake.mp3");
        std::fs::write(&text, "not audio").unwrap();
        std::fs::write(&fake_mp3, "not audio").unwrap();

        for path in [&text, &fake_mp3, &directory.join("missing.mp3")] {
            assert!(read_info(path).is_err(), "{}", path.display());
            assert!(write_tags(path, &shazam_tags(), false).is_err());
        }
        // They are left as they were
        assert_eq!(std::fs::read(&fake_mp3).unwrap(), b"not audio");

        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_format_is_told_from_the_contents_of_the_file_before_its_extension() {
        let directory = scratch_directory("wrong-extension");
        let path = directory.join("song.mp3");
        write_flac(&path);

        write_tags(&path, &shazam_tags(), false).unwrap();

        let tagged_file = read_file(&path).unwrap();
        assert_eq!(tagged_file.file_type(), lofty::file::FileType::Flac);
        assert_eq!(
            tagged_file.primary_tag().unwrap().title().as_deref(),
            Some("Title")
        );
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn the_album_artist_the_numbers_and_the_identifier_are_written() {
        let files = untagged_files("tags-album-details");
        let tags = TrackTags {
            album_artist: Some("Album artist".to_string()),
            track_number: Some(3),
            track_total: Some(12),
            disc_number: Some(2),
            isrc: Some("FR0Z21000064".to_string()),
            source: "MusicBrainz".to_string(),
            ..shazam_tags()
        };

        for path in &files {
            write_tags(path, &tags, false).unwrap();

            let tag = primary_tag(path);
            assert_eq!(
                tag.get_string(ItemKey::AlbumArtist),
                Some("Album artist"),
                "{}",
                path.display()
            );
            assert_eq!(tag.get_string(ItemKey::Isrc), Some("FR0Z21000064"));
            assert_eq!(tag.track(), Some(3));
            assert_eq!(tag.track_total(), Some(12));
            assert_eq!(tag.disk(), Some(2));
            // The source is told to the user, not written
            assert!(
                tag.items()
                    .all(|item| { item.value().text() != Some("MusicBrainz") })
            );

            // Writing the same tags again changes nothing
            let written = std::fs::read(path).unwrap();
            write_tags(path, &tags, false).unwrap();
            assert_eq!(std::fs::read(path).unwrap(), written);
        }
        remove_directory_of(&files);
    }

    #[test]
    fn the_numbers_that_a_file_has_are_kept_when_asked_to() {
        let files = untagged_files("tags-keep-numbers");
        let tags = TrackTags {
            album_artist: Some("Album artist".to_string()),
            track_number: Some(3),
            track_total: Some(12),
            ..shazam_tags()
        };

        for path in &files {
            edit_primary_tag(path, |tag| {
                tag.set_track(7);
                tag.insert_text(ItemKey::AlbumArtist, "My album artist".to_string());
            });
            write_tags(path, &tags, true).unwrap();

            let tag = primary_tag(path);
            assert_eq!(tag.track(), Some(7), "{}", path.display());
            assert_eq!(
                tag.get_string(ItemKey::AlbumArtist),
                Some("My album artist")
            );
            // What the file didn't have is written
            assert_eq!(tag.track_total(), Some(12));

            write_tags(path, &tags, false).unwrap();
            let tag = primary_tag(path);
            assert_eq!(tag.track(), Some(3));
            assert_eq!(tag.get_string(ItemKey::AlbumArtist), Some("Album artist"));
        }
        remove_directory_of(&files);
    }

    #[test]
    fn what_a_file_tells_about_its_song_is_read() {
        let files = untagged_files("tags-info");
        let wav = &files[0];

        let info = read_info(wav).unwrap();
        assert_eq!(info.title, None);
        assert_eq!(info.artist, None);
        assert!(!info.has_title_and_artist());
        // The WAV file of the tests lasts 3 seconds
        assert_eq!(info.duration, Some(Duration::from_secs(3)));

        edit_primary_tag(wav, |tag| {
            tag.set_title("  My title ".to_string());
            tag.set_artist("   ".to_string());
        });
        let info = read_info(wav).unwrap();
        assert_eq!(info.title.as_deref(), Some("My title"));
        assert_eq!(info.artist, None);
        assert!(!info.has_title_and_artist());
        remove_directory_of(&files);
    }

    #[test]
    fn covers_are_images_that_can_be_embedded() {
        assert!(is_supported_cover(PNG_COVER));
        assert!(is_supported_cover(JPEG_COVER));
        assert!(!is_supported_cover(b""));
        assert!(!is_supported_cover(b"<html>Not found</html>"));
    }

    #[test]
    fn years_are_four_digit_numbers() {
        assert_eq!(parse_year("2014"), Some(2014));
        assert_eq!(parse_year(" 1969 "), Some(1969));
        assert_eq!(parse_year(""), None);
        assert_eq!(parse_year("14"), None);
        assert_eq!(parse_year("2014-05-12"), None);
        assert_eq!(parse_year("unknown"), None);
    }

    #[test]
    fn the_cover_is_not_part_of_what_is_logged() {
        let mut tags = shazam_tags();
        tags.cover = Some(vec![7; 300_000]);
        let logged = format!("{:?}", tags);
        assert!(logged.contains("<300000 bytes>"), "{logged}");
        assert!(logged.len() < 300, "{logged}");
    }
}
