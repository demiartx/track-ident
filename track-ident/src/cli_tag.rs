use gettextrs::gettext;
use log::{error, info, warn};
use std::cell::Cell;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::core::batch_tagging::{
    BatchEvent, BatchOptions, FileOutcome, Renaming, ShazamRecognizer, collect_audio_files,
    tag_files,
};
use crate::core::metadata_sources::MetadataSource;
use crate::core::musicbrainz::MusicBrainz;
use crate::utils::tag_writer::TrackTags;

pub struct TagParameters {
    /// The files to tag, and the directories whose audio files are to be
    pub inputs: Vec<PathBuf>,
    pub options: BatchOptions,
    /// Look the songs up on MusicBrainz for what Shazam doesn't know
    pub use_musicbrainz: bool,
}

/// Run the `tag` subcommand: recognize each file and write its tags, printing
/// the song found for each to the standard output. Return whether every file
/// got its tags: this is false when one of them was left for the user to
/// check.
pub fn tag_main(parameters: TagParameters) -> bool {
    let files = collect_audio_files(&parameters.inputs);
    if files.is_empty() {
        error!("{}", gettext("No audio file to tag was found"));
        return false;
    }
    if parameters.options.dry_run {
        info!("{}", gettext("Dry run: no file will be changed"));
    }

    let recognizer = ShazamRecognizer::new();
    let musicbrainz = MusicBrainz::new();
    let sources: &[&dyn MetadataSource] = if parameters.use_musicbrainz {
        &[&musicbrainz]
    } else {
        &[]
    };
    // Set once the reader of the standard output has gone
    let output_closed = Cell::new(false);

    let summary = glib::MainContext::default().block_on(tag_files(
        &recognizer,
        sources,
        &files,
        &parameters.options,
        |event| match event {
            BatchEvent::Started(index) => {
                info!("[{}/{}] {}", index + 1, files.len(), files[index].display());
            }
            BatchEvent::Retrying(_index, reason, pause) => {
                warn!(
                    "{} {}",
                    reason,
                    gettext("Trying again in %s seconds")
                        .replace("%s", &pause.as_secs().to_string())
                );
            }
            BatchEvent::Finished(index, outcome) => {
                let path = files[index].display();
                // The path that the file has now, when it was renamed
                let mut current_path = path.to_string();
                match &outcome {
                    FileOutcome::Tagged(_, Renaming::RenamedTo(renamed)) => {
                        info!(
                            "{}",
                            gettext("Renamed to %s").replace("%s", &file_name_of(renamed))
                        );
                        current_path = renamed.display().to_string();
                    }
                    FileOutcome::Tagged(_, Renaming::Failed(reason)) => {
                        warn!(
                            "{}: {} {}",
                            path,
                            gettext("The file was tagged, but could not be renamed:"),
                            reason
                        );
                    }
                    _ => {}
                }
                match outcome {
                    FileOutcome::Tagged(tags, _) | FileOutcome::Identified(tags) => {
                        info!(
                            "{}",
                            gettext("Song information from %s").replace("%s", &tags.source)
                        );
                        let line = format!("{}: {}", current_path, describe_song(&tags));
                        if writeln!(std::io::stdout(), "{}", line).is_err() {
                            // The reader closed the pipe early (`track-ident ... | head`)
                            output_closed.set(true);
                        }
                    }
                    FileOutcome::AlreadyTagged => {
                        info!("{}: {}", path, gettext("Already tagged, left as it is"));
                    }
                    FileOutcome::NeedsReview(tags, reason) => {
                        warn!(
                            "{}: {} ({} - {}). {}",
                            path,
                            reason,
                            tags.artist,
                            tags.title,
                            gettext("File left as it is: check it, then pass --accept-mismatch to tag it with this song")
                        );
                    }
                    FileOutcome::NoMatch => {
                        error!("{}: {}", path, gettext("No match for this song"));
                    }
                    FileOutcome::Failed(reason) => {
                        error!("{}: {}", path, reason);
                    }
                    FileOutcome::Cancelled => {}
                }
            }
        },
        || output_closed.get(),
    ));

    info!("{}", summary.describe(parameters.options.dry_run));

    summary.is_complete() || output_closed.get()
}

fn file_name_of(path: &Path) -> String {
    match path.file_name() {
        Some(file_name) => file_name.to_string_lossy().into_owned(),
        None => path.display().to_string(),
    }
}

/// "Artist - Title", followed by the album and the year of the song in
/// parentheses when they are known
fn describe_song(tags: &TrackTags) -> String {
    let mut description = format!("{} - {}", tags.artist, tags.title);

    let details: Vec<&str> = [tags.album.as_deref(), tags.year.as_deref()]
        .into_iter()
        .flatten()
        .filter(|detail| !detail.is_empty())
        .collect();
    if !details.is_empty() {
        description.push_str(&format!(" ({})", details.join(", ")));
    }
    description
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(album: Option<&str>, year: Option<&str>) -> TrackTags {
        TrackTags {
            title: "Title".to_string(),
            artist: "Artist".to_string(),
            album: album.map(str::to_string),
            year: year.map(str::to_string),
            ..TrackTags::default()
        }
    }

    #[test]
    fn songs_are_described_with_what_is_known_of_them() {
        assert_eq!(describe_song(&tags(None, None)), "Artist - Title");
        assert_eq!(
            describe_song(&tags(Some("Album"), None)),
            "Artist - Title (Album)"
        );
        assert_eq!(
            describe_song(&tags(Some("Album"), Some("2020"))),
            "Artist - Title (Album, 2020)"
        );
        assert_eq!(
            describe_song(&tags(Some(""), Some("2020"))),
            "Artist - Title (2020)"
        );
    }
}
