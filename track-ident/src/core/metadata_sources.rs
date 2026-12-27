//! The services that know more about a song than Shazam tells, such as
//! MusicBrainz, and the rules that pick what they answer.
//!
//! A source is asked for the recordings that go by a title, an artist or an
//! identifier, and answers with candidates. Which of them, if any, is the
//! song of the file is decided here, the same way for every source.

use std::error::Error;
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use crate::utils::tag_writer::TrackTags;
use crate::utils::track_matching::{core_title, similarity, words};

/// What `async fn` would return, in a trait that is used as `dyn`
pub type SourceFuture<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

/// What a source is asked about
#[derive(Debug, Clone, PartialEq)]
pub struct TrackQuery {
    pub title: String,
    pub artist: Option<String>,
    /// The identifier of the recording, when Shazam gave one
    pub isrc: Option<String>,
}

/// A recording that a source answers with
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrackCandidate {
    /// What the source knows, without the cover
    pub tags: TrackTags,
    pub length: Option<Duration>,
    /// Whether this is the recording that has the identifier of the query
    pub found_by_isrc: bool,
    /// How good a choice the album of `tags` is among the releases that the
    /// recording is on: the original album ranks above a compilation. Only
    /// compared between the candidates of the same source.
    pub release_rank: i32,
    /// Where the cover of the album can be downloaded from, the best first
    pub cover_urls: Vec<String>,
}

pub trait MetadataSource {
    /// The name of the service, as told to the user
    fn name(&self) -> &'static str;

    /// The recordings that the source knows for QUERY
    fn find<'a>(
        &'a self,
        query: &'a TrackQuery,
    ) -> SourceFuture<'a, Result<Vec<TrackCandidate>, Box<dyn Error>>>;

    /// The cover at one of the URLs of a candidate of this source
    fn download_cover<'a>(
        &'a self,
        url: &'a str,
    ) -> SourceFuture<'a, Result<Vec<u8>, Box<dyn Error>>>;
}

/// What is known of the song that candidates are compared with
#[derive(Debug, Clone, Copy)]
pub struct Wanted<'a> {
    pub title: &'a str,
    pub artist: Option<&'a str>,
    /// How long the audio of the file is
    pub duration: Option<Duration>,
    pub evidence: Evidence,
}

/// How the title and the artist that candidates are compared with are known
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Evidence {
    /// The audio was recognized, and what the file tells doesn't contradict
    /// it: a candidate only has to be the same song
    Recognized,
    /// They are only what the name or the tags of the file tell: a candidate
    /// has to leave no doubt, as nothing else backs it
    FileOnly,
}

/// The candidate that is the song described by WANTED, if any of them is
/// without a doubt
pub fn best_candidate<'a>(
    candidates: &'a [TrackCandidate],
    wanted: &Wanted,
) -> Option<&'a TrackCandidate> {
    let fitting: Vec<&TrackCandidate> = candidates
        .iter()
        .filter(|candidate| fits(candidate, wanted))
        .collect();

    // A title alone is shared by songs of many artists: without an artist
    // to tell them apart, they must all be by the same one
    if wanted.artist.is_none()
        && fitting
            .iter()
            .any(|candidate| !same_artist(&candidate.tags.artist, &fitting[0].tags.artist))
    {
        return None;
    }

    fitting.into_iter().max_by(|first, second| {
        let key = |candidate: &TrackCandidate| {
            (
                candidate.found_by_isrc,
                // The version too: "Title (Extended Mix)" over "Title"
                (similarity(&candidate.tags.title, wanted.title) * 100.0) as i32,
                candidate.release_rank,
            )
        };
        key(first).cmp(&key(second)).then_with(|| {
            // The closest duration
            let gap = |candidate: &TrackCandidate| duration_gap(candidate, wanted);
            gap(second).cmp(&gap(first))
        })
    })
}

fn fits(candidate: &TrackCandidate, wanted: &Wanted) -> bool {
    let title_alike = similarity(
        &core_title(&candidate.tags.title),
        &core_title(wanted.title),
    );
    // A recording found by its identifier is the right one unless its title
    // is another one altogether, which tells a wrong identifier
    let title_fits = title_alike >= if candidate.found_by_isrc { 0.5 } else { 0.85 };

    let artist_fits = match wanted.artist {
        Some(artist) => same_artist(&candidate.tags.artist, artist),
        None => true,
    };

    let gap = duration_gap(candidate, wanted);
    let duration_fits = match (wanted.evidence, wanted.artist) {
        // The identifier is the one of the recording that was recognized,
        // even when the file only holds a part of it
        (Evidence::Recognized, _) if candidate.found_by_isrc => true,
        // Another version of the song (a radio edit, a live recording) is
        // not the one of the file
        (Evidence::Recognized, _) => gap.is_none_or(|gap| gap <= tolerance(wanted, 10, 5)),
        (Evidence::FileOnly, Some(_)) => gap.is_none_or(|gap| gap <= tolerance(wanted, 7, 4)),
        // With a title as the only clue, the duration has to confirm it
        (Evidence::FileOnly, None) => gap.is_some_and(|gap| gap <= Duration::from_secs(3)),
    };

    title_fits && artist_fits && duration_fits
}

/// How far the length of CANDIDATE is from the duration of the file, when
/// both are known
fn duration_gap(candidate: &TrackCandidate, wanted: &Wanted) -> Option<Duration> {
    Some(candidate.length?.abs_diff(wanted.duration?))
}

/// The gap that is allowed between two durations of the same recording: at
/// least SECONDS, or PERCENT of the duration of the file when that is more
fn tolerance(wanted: &Wanted, seconds: u64, percent: u32) -> Duration {
    let relative = wanted.duration.unwrap_or_default() * percent / 100;
    relative.max(Duration::from_secs(seconds))
}

/// Whether two credits are for the same artist: "Stupeflip" is the artist of
/// a song by "Stupeflip feat. Cadillac"
pub fn same_artist(first: &str, second: &str) -> bool {
    if similarity(first, second) >= 0.75 {
        return true;
    }
    let (first_words, second_words) = (words(first), words(second));
    let (shorter, longer) = if first_words.len() <= second_words.len() {
        (first_words, second_words)
    } else {
        (second_words, first_words)
    };
    shorter.concat().chars().count() >= 3 && shorter.iter().all(|word| longer.contains(word))
}

/// Whether two names are for the same album: "Album" and "Album (Deluxe
/// Edition)" share their cover
pub fn same_album(first: &str, second: &str) -> bool {
    similarity(&core_title(first), &core_title(second)) >= 0.8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(title: &str, artist: &str, seconds: Option<u64>) -> TrackCandidate {
        TrackCandidate {
            tags: TrackTags {
                title: title.to_string(),
                artist: artist.to_string(),
                ..TrackTags::default()
            },
            length: seconds.map(Duration::from_secs),
            ..TrackCandidate::default()
        }
    }

    fn recognized<'a>(title: &'a str, artist: &'a str, seconds: Option<u64>) -> Wanted<'a> {
        Wanted {
            title,
            artist: Some(artist),
            duration: seconds.map(Duration::from_secs),
            evidence: Evidence::Recognized,
        }
    }

    fn from_file<'a>(title: &'a str, artist: Option<&'a str>, seconds: Option<u64>) -> Wanted<'a> {
        Wanted {
            title,
            artist,
            duration: seconds.map(Duration::from_secs),
            evidence: Evidence::FileOnly,
        }
    }

    fn title_of(candidate: Option<&TrackCandidate>) -> Option<&str> {
        candidate.map(|candidate| candidate.tags.title.as_str())
    }

    #[test]
    fn the_same_song_by_the_same_artist_is_picked() {
        let candidates = [
            candidate("Da Funk", "Daft Punk", Some(330)),
            candidate("Around the World", "Daft Punk", Some(430)),
            candidate("Around the World", "Red Hot Chili Peppers", Some(238)),
        ];
        let best = best_candidate(
            &candidates,
            &recognized("Around The World", "Daft Punk", Some(429)),
        );
        assert_eq!(best, Some(&candidates[1]));

        assert_eq!(
            best_candidate(&candidates, &recognized("Harder", "Daft Punk", Some(429))),
            None
        );
        assert_eq!(
            best_candidate(&[], &recognized("Title", "Artist", None)),
            None
        );
    }

    #[test]
    fn a_featured_artist_does_not_make_another_song() {
        let candidates = [candidate("Stupeflip vite !!!", "Stupeflip", Some(278))];
        let wanted = recognized(
            "Stupeflip vite !!! (feat. Cadillac)",
            "Stupeflip & Cadillac",
            Some(279),
        );
        assert_eq!(best_candidate(&candidates, &wanted), Some(&candidates[0]));

        assert!(same_artist("Stupeflip", "Stupeflip feat. Cadillac"));
        assert!(same_artist("Simon & Garfunkel", "Garfunkel, Simon"));
        assert!(!same_artist("Daft Punk", "Punk Rockers United"));
        assert!(!same_artist("U2", "U2 Tribute Band"));
    }

    #[test]
    fn another_version_of_the_song_is_left_out_by_its_duration() {
        let candidates = [
            candidate("Around the World", "Daft Punk", Some(240)),
            candidate("Around the World", "Daft Punk", Some(430)),
        ];
        let best = best_candidate(
            &candidates,
            &recognized("Around the World", "Daft Punk", Some(428)),
        );
        assert_eq!(best, Some(&candidates[1]));

        // None of them lasts as long as the file
        assert_eq!(
            best_candidate(
                &candidates,
                &recognized("Around the World", "Daft Punk", Some(600))
            ),
            None
        );

        // A duration that is not known doesn't rule a candidate out
        let unknown = [candidate("Around the World", "Daft Punk", None)];
        assert!(
            best_candidate(
                &unknown,
                &recognized("Around the World", "Daft Punk", Some(428))
            )
            .is_some()
        );
        assert!(
            best_candidate(
                &candidates,
                &recognized("Around the World", "Daft Punk", None)
            )
            .is_some()
        );
    }

    #[test]
    fn the_recording_that_has_the_identifier_comes_first() {
        let mut by_isrc = candidate("Around the World (Radio Edit)", "Daft Punk", Some(238));
        by_isrc.found_by_isrc = true;
        let mut album_version = candidate("Around the World", "Daft Punk", Some(239));
        album_version.release_rank = 100;
        let candidates = [album_version, by_isrc];

        let best = best_candidate(
            &candidates,
            &recognized("Around the World", "Daft Punk", Some(238)),
        );
        assert_eq!(best, Some(&candidates[1]));
    }

    #[test]
    fn the_recording_that_has_the_identifier_fits_an_excerpt_of_it() {
        let mut by_isrc = candidate("Around the World", "Daft Punk", Some(430));
        by_isrc.found_by_isrc = true;
        let by_title = candidate("Around the World", "Daft Punk", Some(430));
        let wanted = recognized("Around the World", "Daft Punk", Some(12));

        assert!(best_candidate(&[by_isrc], &wanted).is_some());
        assert_eq!(best_candidate(&[by_title], &wanted), None);
    }

    #[test]
    fn an_identifier_that_leads_to_another_title_is_not_trusted() {
        let mut by_isrc = candidate("Something Else Entirely", "Daft Punk", Some(238));
        by_isrc.found_by_isrc = true;

        assert_eq!(
            best_candidate(
                &[by_isrc],
                &recognized("Around the World", "Daft Punk", Some(238))
            ),
            None
        );
    }

    #[test]
    fn the_better_release_is_picked_among_equal_recordings() {
        let mut compilation = candidate("Title", "Artist", Some(200));
        compilation.tags.album = Some("Hits of the Year".to_string());
        compilation.release_rank = 10;
        let mut album = candidate("Title", "Artist", Some(200));
        album.tags.album = Some("The Album".to_string());
        album.release_rank = 70;
        let candidates = [compilation, album];

        let best = best_candidate(&candidates, &recognized("Title", "Artist", Some(200)));
        assert_eq!(best, Some(&candidates[1]));
    }

    #[test]
    fn the_version_that_the_file_names_is_preferred() {
        let candidates = [
            candidate("Funk Star", "Some Artist", Some(370)),
            candidate("Funk Star (Extended Mix)", "Some Artist", Some(371)),
        ];
        let best = best_candidate(
            &candidates,
            &from_file("Funk Star [Extended Mix]", None, Some(371)),
        );
        assert_eq!(title_of(best), Some("Funk Star (Extended Mix)"));
    }

    #[test]
    fn a_title_alone_needs_the_duration_to_confirm_it() {
        let candidates = [candidate("Funk Star", "Some Artist", Some(372))];

        assert!(best_candidate(&candidates, &from_file("Funk Star", None, Some(371))).is_some());
        // Too far, unknown on one side, or unknown on the other
        assert_eq!(
            best_candidate(&candidates, &from_file("Funk Star", None, Some(380))),
            None
        );
        assert_eq!(
            best_candidate(&candidates, &from_file("Funk Star", None, None)),
            None
        );
        let unknown = [candidate("Funk Star", "Some Artist", None)];
        assert_eq!(
            best_candidate(&unknown, &from_file("Funk Star", None, Some(371))),
            None
        );
    }

    #[test]
    fn a_title_that_several_artists_share_is_not_guessed() {
        let candidates = [
            candidate("Funk Star", "Some Artist", Some(371)),
            candidate("Funk Star", "Another Artist", Some(372)),
        ];
        assert_eq!(
            best_candidate(&candidates, &from_file("Funk Star", None, Some(371))),
            None
        );

        // The artist that the file names tells them apart
        let best = best_candidate(
            &candidates,
            &from_file("Funk Star", Some("Another Artist"), Some(371)),
        );
        assert_eq!(best, Some(&candidates[1]));
    }

    #[test]
    fn albums_are_compared_without_their_edition() {
        assert!(same_album(
            "The Hypnoflip Invasion",
            "The Hypnoflip Invasion"
        ));
        assert!(same_album("Homework", "Homework (Deluxe Edition)"));
        assert!(!same_album("Homework", "Alive 2007"));
    }
}
