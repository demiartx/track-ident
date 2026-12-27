//! MusicBrainz as a source of what to write to the tags of a song: it knows
//! the album that a recording comes from, its position on it and the artist
//! of the album, which Shazam doesn't tell.
//!
//! See https://musicbrainz.org/doc/MusicBrainz_API

use glib::source::Priority;
use log::{debug, trace};
use serde_json::Value;
use soup::prelude::SessionExt;
use std::cell::{Cell, RefCell};
use std::cmp::Reverse;
use std::collections::HashMap;
use std::error::Error;
use std::time::{Duration, Instant};

use crate::core::metadata_sources::{MetadataSource, SourceFuture, TrackCandidate, TrackQuery};
use crate::utils::tag_writer::TrackTags;

pub const SOURCE_NAME: &str = "MusicBrainz";

/// MusicBrainz requires each application to tell who its requests come from
/// and where its maintainers can be reached
const USER_AGENT: &str = concat!(
    "track-ident/",
    env!("CARGO_PKG_VERSION"),
    " ( https://github.com/demiartx/track-ident )"
);

/// MusicBrainz allows one request per second to each application
const REQUEST_INTERVAL: Duration = Duration::from_millis(1100);

/// How many times a request is sent when the server answers that it is busy.
/// It does so to everyone when it gets too many requests at once, which is
/// often: at times, more than half of the requests are refused. The limit
/// that all the applications share is reset every second or two, so the
/// request is sent again at the pace that the server asks for.
const MAX_ATTEMPTS: u32 = 10;

/// After this many searches in a row that the server was too busy to answer,
/// the next ones are only sent once, until one is answered: a batch is not
/// slowed down by twenty seconds a file while MusicBrainz is down
const MAX_BUSY_SEARCHES: u32 = 2;

/// How many recordings are asked for: the right one is not always the first
/// of those that share a title
const RESULT_LIMIT: u32 = 25;

pub struct MusicBrainz {
    session: soup::Session,
    last_request: Cell<Option<Instant>>,
    /// How many searches in a row were given up
    busy_searches: Cell<u32>,
    /// The answers received so far, by the URL of their request: a file that
    /// was recognized in a preview is tagged without asking again
    answers: RefCell<HashMap<String, Value>>,
}

impl MusicBrainz {
    pub fn new() -> Self {
        let session = soup::Session::new();
        session.set_timeout(20);
        session.set_idle_timeout(2);
        session.set_user_agent(USER_AGENT);

        MusicBrainz {
            session,
            last_request: Cell::new(None),
            busy_searches: Cell::new(0),
            answers: RefCell::new(HashMap::new()),
        }
    }

    /// The answer of the search for the recordings that match LUCENE_QUERY
    async fn search(&self, lucene_query: &str) -> Result<Value, Box<dyn Error>> {
        let url = format!(
            "https://musicbrainz.org/ws/2/recording?query={}&fmt=json&limit={}",
            glib::Uri::escape_string(lucene_query, None, false),
            RESULT_LIMIT
        );
        if let Some(answer) = self.answers.borrow().get(&url) {
            return Ok(answer.clone());
        }

        let mut attempt = 1;
        loop {
            if let Some(last_request) = self.last_request.get() {
                let wait =
                    (last_request + REQUEST_INTERVAL).saturating_duration_since(Instant::now());
                if !wait.is_zero() {
                    glib::timeout_future(wait).await;
                }
            }
            self.last_request.set(Some(Instant::now()));

            let message = soup::Message::new("GET", &url)?;
            trace!("Sending request to MusicBrainz: {}", url);
            let body = self
                .session
                .send_and_read_future(&message, Priority::DEFAULT)
                .await?;
            let status = message.status_code();
            debug!("MusicBrainz answered {} to {}", status, url);

            if status == 200 {
                let answer: Value = serde_json::from_slice(&body[..])?;
                self.answers.borrow_mut().insert(url, answer.clone());
                self.busy_searches.set(0);
                return Ok(answer);
            }

            let is_busy = matches!(status, 429 | 503);
            let max_attempts = if self.busy_searches.get() >= MAX_BUSY_SEARCHES {
                1
            } else {
                MAX_ATTEMPTS
            };
            if !is_busy || attempt >= max_attempts {
                if is_busy {
                    self.busy_searches.set(self.busy_searches.get() + 1);
                }
                return Err(format!("MusicBrainz answered with the HTTP status {}", status).into());
            }

            // The server tells how long to wait, usually a second
            let retry_after = message
                .response_headers()
                .and_then(|headers| headers.one("Retry-After"))
                .and_then(|seconds| seconds.trim().parse::<u64>().ok())
                .unwrap_or(1)
                .clamp(1, 10);
            glib::timeout_future(Duration::from_secs(retry_after)).await;
            attempt += 1;
        }
    }
}

impl MetadataSource for MusicBrainz {
    fn name(&self) -> &'static str {
        SOURCE_NAME
    }

    fn find<'a>(
        &'a self,
        query: &'a TrackQuery,
    ) -> SourceFuture<'a, Result<Vec<TrackCandidate>, Box<dyn Error>>> {
        Box::pin(async move {
            // The identifier leads to the very recording that Shazam
            // recognized, when MusicBrainz has it
            if let Some(isrc) = query.isrc.as_deref().and_then(valid_isrc) {
                let answer = self.search(&format!("isrc:{}", isrc)).await?;
                let candidates = candidates_from(&answer, Some(isrc.as_str()));
                if !candidates.is_empty() {
                    return Ok(candidates);
                }
            }

            match lucene_query(&query.title, query.artist.as_deref()) {
                Some(lucene_query) => {
                    let answer = self.search(&lucene_query).await?;
                    Ok(candidates_from(&answer, None))
                }
                None => Ok(vec![]),
            }
        })
    }

    fn download_cover<'a>(
        &'a self,
        url: &'a str,
    ) -> SourceFuture<'a, Result<Vec<u8>, Box<dyn Error>>> {
        Box::pin(async move {
            // The Cover Art Archive redirects to the image, or answers 404
            // for a release that has no cover
            let message = soup::Message::new("GET", url)?;
            let body = self
                .session
                .send_and_read_future(&message, Priority::DEFAULT)
                .await?;
            let status = message.status_code();
            debug!("The Cover Art Archive answered {} to {}", status, url);

            if status != 200 {
                return Err(format!("No cover at {} (HTTP status {})", url, status).into());
            }
            Ok(body[..].to_vec())
        })
    }
}

/// ISRC in the form that MusicBrainz indexes, when it looks like one: twelve
/// letters and digits, written with or without dashes
fn valid_isrc(isrc: &str) -> Option<String> {
    let isrc: String = isrc
        .chars()
        .filter(|character| *character != '-' && !character.is_whitespace())
        .collect::<String>()
        .to_uppercase();

    (isrc.len() == 12 && isrc.bytes().all(|byte| byte.is_ascii_alphanumeric())).then_some(isrc)
}

/// The search for the recordings whose title holds the words of TITLE in a
/// row, by an artist that has one of the words of ARTIST in its name when
/// one is given. This is `None` when TITLE has nothing to search for.
///
/// The artist is searched loosely, as services disagree on how to write
/// several artists ("A & B", "A feat. B"): which recording is by the right
/// artist is decided from the answer.
fn lucene_query(title: &str, artist: Option<&str>) -> Option<String> {
    let title = crate::utils::track_matching::core_title(title);
    let title = without_lucene_syntax(&title);
    if title.is_empty() {
        return None;
    }
    let mut query = format!("recording:\"{}\"", title);

    if let Some(artist) = artist.map(without_lucene_syntax)
        && !artist.is_empty()
    {
        query.push_str(&format!(" AND artist:({})", artist));
    }
    Some(query)
}

/// TEXT with the characters and the words that mean something to the search
/// engine of MusicBrainz replaced by spaces
fn without_lucene_syntax(text: &str) -> String {
    let text: String = text
        .chars()
        .map(|character| match character {
            '+' | '-' | '&' | '|' | '!' | '(' | ')' | '{' | '}' | '[' | ']' | '^' | '"' | '~'
            | '*' | '?' | ':' | '\\' | '/' => ' ',
            other => other,
        })
        .collect();

    text.split_whitespace()
        .filter(|word| !matches!(*word, "AND" | "OR" | "NOT" | "TO"))
        .collect::<Vec<&str>>()
        .join(" ")
}

/// The recordings of an answer to a search. ISRC is the identifier that they
/// were searched by, if they were.
fn candidates_from(answer: &Value, isrc: Option<&str>) -> Vec<TrackCandidate> {
    answer["recordings"]
        .as_array()
        .map(|recordings| {
            recordings
                .iter()
                .filter_map(|recording| candidate_from(recording, isrc))
                .collect()
        })
        .unwrap_or_default()
}

fn candidate_from(recording: &Value, isrc: Option<&str>) -> Option<TrackCandidate> {
    let title = recording["title"].as_str()?;
    let artist = credit(&recording["artist-credit"])?;

    // A video of the song is not the recording that an audio file holds
    if recording["video"].as_bool() == Some(true) {
        return None;
    }

    // The release that the album is taken from: the best, and the earliest
    // of the best ones
    let release = recording["releases"].as_array().and_then(|releases| {
        releases.iter().max_by_key(|release| {
            let date = release["date"].as_str().filter(|date| !date.is_empty());
            (release_rank(release), Reverse(date.unwrap_or("9999")))
        })
    });
    // The disc of the release that the recording is on
    let medium = release.map(|release| &release["media"][0]);

    let number = |value: &Value| value.as_u64().and_then(|number| u32::try_from(number).ok());
    let length = number(&recording["length"])
        .or_else(|| medium.and_then(|medium| number(&medium["track"][0]["length"])));

    let year = release
        .and_then(|release| year_of(&release["date"]))
        .or_else(|| year_of(&recording["first-release-date"]));

    let has_several_discs = release.is_some_and(|release| release["count"].as_u64() > Some(1));

    let mut cover_urls = vec![];
    if let Some(release) = release {
        if let Some(id) = release["id"].as_str() {
            cover_urls.push(format!(
                "https://coverartarchive.org/release/{}/front-1200",
                id
            ));
        }
        // The cover of another edition of the same album
        if let Some(id) = release["release-group"]["id"].as_str() {
            cover_urls.push(format!(
                "https://coverartarchive.org/release-group/{}/front-1200",
                id
            ));
        }
    }

    Some(TrackCandidate {
        tags: TrackTags {
            title: title.to_string(),
            artist: artist.clone(),
            album: release
                .and_then(|release| release["title"].as_str())
                .map(str::to_string),
            // Left out of the answer when it is the artist of the recording
            album_artist: release
                .map(|release| credit(&release["artist-credit"]).unwrap_or(artist.clone())),
            year,
            genre: genre_of(&recording["tags"]),
            track_number: medium
                .and_then(|medium| number(&medium["track-offset"]))
                .map(|offset| offset + 1),
            track_total: medium.and_then(|medium| number(&medium["track-count"])),
            disc_number: medium
                .filter(|_| has_several_discs)
                .and_then(|medium| number(&medium["position"])),
            isrc: isrc.or(recording["isrcs"][0].as_str()).map(str::to_string),
            cover: None,
            source: SOURCE_NAME.to_string(),
        },
        length: length.map(|milliseconds| Duration::from_millis(milliseconds.into())),
        found_by_isrc: isrc.is_some(),
        release_rank: release.map(release_rank).unwrap_or(i32::MIN),
        cover_urls,
    })
}

/// The names of the artists of a credit, with the words that join them:
/// "Daft Punk feat. Pharrell Williams"
fn credit(credit: &Value) -> Option<String> {
    let mut names = String::new();
    for artist in credit.as_array()? {
        names.push_str(artist["name"].as_str()?);
        names.push_str(artist["joinphrase"].as_str().unwrap_or(""));
    }
    let names = names.trim();
    (!names.is_empty()).then(|| names.to_string())
}

fn year_of(date: &Value) -> Option<String> {
    let year = date.as_str()?.get(..4)?;
    year.bytes()
        .all(|byte| byte.is_ascii_digit())
        .then(|| year.to_string())
}

/// The tag that the most users gave to the recording, when more than one
/// did: a tag that a single user gave is too often a comment
fn genre_of(tags: &Value) -> Option<String> {
    let (count, name) = tags
        .as_array()?
        .iter()
        .filter_map(|tag| Some((tag["count"].as_i64()?, tag["name"].as_str()?)))
        .max_by_key(|(count, _)| *count)?;
    if count < 2 {
        return None;
    }

    // Tags are in lowercase: "hip hop" is written "Hip Hop"
    let capitalized: Vec<String> = name
        .split(' ')
        .map(|word| {
            let mut letters = word.chars();
            match letters.next() {
                Some(first) => first.to_uppercase().chain(letters).collect(),
                None => String::new(),
            }
        })
        .collect();
    Some(capitalized.join(" "))
}

/// How good a choice RELEASE is as the album of a recording that is on
/// several: the original album is what a listener expects, rather than a
/// compilation, a DJ mix or a bootleg that the song was put on later
fn release_rank(release: &Value) -> i32 {
    let mut rank = match release["status"].as_str() {
        Some("Official") => 40,
        Some("Promotion") => 10,
        Some("Bootleg" | "Pseudo-Release" | "Withdrawn" | "Cancelled") => -20,
        _ => 0,
    };

    let group = &release["release-group"];
    rank += match group["primary-type"].as_str() {
        Some("Album") => 30,
        Some("EP") => 20,
        Some("Single") => 10,
        _ => 0,
    };
    for secondary_type in group["secondary-types"].as_array().into_iter().flatten() {
        rank -= match secondary_type.as_str() {
            Some("DJ-mix") => 45,
            _ => 30,
        };
    }

    if credit(&release["artist-credit"]).as_deref() == Some("Various Artists") {
        rank -= 30;
    }
    rank
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The answer of MusicBrainz to the search of an identifier, cut down to
    /// two of its releases
    fn isrc_answer() -> Value {
        json!({
            "created": "2026-12-27T01:51:00.000Z",
            "count": 1,
            "offset": 0,
            "recordings": [{
                "id": "c69da700-a1bc-4db8-a9a6-c3c7328fc844",
                "score": 100,
                "title": "Stupeflip vite !!!",
                "length": 278280,
                "video": null,
                "artist-credit": [{"name": "Stupeflip", "artist": {"name": "Stupeflip"}}],
                "first-release-date": "2011-01-02",
                "isrcs": ["FR0Z21000064"],
                "releases": [
                    {
                        "id": "11111111-aaaa-4aaa-8aaa-111111111111",
                        "count": 1,
                        "title": "The Hypnoflip Invasion",
                        "status": "Official",
                        "date": "2011-02-28",
                        "country": "XW",
                        "track-count": 21,
                        "release-group": {
                            "id": "33333333-cccc-4ccc-8ccc-333333333333",
                            "primary-type": "Album"
                        },
                        "media": [{
                            "position": 1,
                            "format": "Digital Media",
                            "track": [{"number": "2", "title": "Stupeflip vite !!!", "length": 278280}],
                            "track-count": 21,
                            "track-offset": 1
                        }]
                    },
                    {
                        "id": "22222222-bbbb-4bbb-8bbb-222222222222",
                        "count": 2,
                        "title": "The Hypnoflip Invasion",
                        "status": "Official",
                        "date": "2011-01-02",
                        "country": "FR",
                        "track-count": 32,
                        "release-group": {
                            "id": "33333333-cccc-4ccc-8ccc-333333333333",
                            "primary-type": "Album"
                        },
                        "media": [{
                            "position": 1,
                            "format": "CD",
                            "track": [{"number": "2", "title": "Stupeflip Vite !!!", "length": 278000}],
                            "track-count": 21,
                            "track-offset": 1
                        }]
                    }
                ],
                "tags": [
                    {"count": 1, "name": "rock"},
                    {"count": 4, "name": "hip hop"},
                    {"count": 1, "name": "non-music"}
                ]
            }]
        })
    }

    #[test]
    fn a_recording_is_read_with_the_earliest_of_its_best_releases() {
        let candidates = candidates_from(&isrc_answer(), Some("FR0Z21000064"));

        assert_eq!(
            candidates,
            [TrackCandidate {
                tags: TrackTags {
                    title: "Stupeflip vite !!!".to_string(),
                    artist: "Stupeflip".to_string(),
                    album: Some("The Hypnoflip Invasion".to_string()),
                    album_artist: Some("Stupeflip".to_string()),
                    year: Some("2011".to_string()),
                    genre: Some("Hip Hop".to_string()),
                    track_number: Some(2),
                    track_total: Some(21),
                    // The earliest release has two discs
                    disc_number: Some(1),
                    isrc: Some("FR0Z21000064".to_string()),
                    cover: None,
                    source: "MusicBrainz".to_string(),
                },
                length: Some(Duration::from_millis(278280)),
                found_by_isrc: true,
                release_rank: 70,
                cover_urls: vec![
                    "https://coverartarchive.org/release/22222222-bbbb-4bbb-8bbb-222222222222/front-1200"
                        .to_string(),
                    "https://coverartarchive.org/release-group/33333333-cccc-4ccc-8ccc-333333333333/front-1200"
                        .to_string(),
                ],
            }]
        );
    }

    #[test]
    fn the_original_album_is_preferred_to_what_the_song_was_put_on_later() {
        let release =
            |title: &str, status: Value, primary: &str, secondary: Value, artist: Value| {
                json!({
                    "id": "id",
                    "title": title,
                    "status": status,
                    "date": "2000",
                    "artist-credit": artist,
                    "release-group": {"primary-type": primary, "secondary-types": secondary},
                    "media": [{"position": 1, "track-count": 10, "track-offset": 0}]
                })
            };
        let recording = json!({
            "title": "Title",
            "artist-credit": [{"name": "Artist"}],
            "releases": [
                release("Live Mix", json!("Promotion"), "Album", json!(["DJ-mix"]), json!([{"name": "Some DJ"}])),
                release("Hits of the Year", json!("Official"), "Album", json!(["Compilation"]), json!([{"name": "Various Artists"}])),
                release("The Single", json!("Official"), "Single", json!(null), json!(null)),
                release("The Album", json!("Official"), "Album", json!(null), json!(null)),
                release("A Bootleg", json!("Bootleg"), "Album", json!(null), json!(null)),
                release("Unknown", json!(null), "Other", json!(["Compilation"]), json!(null)),
            ]
        });

        let candidate = candidate_from(&recording, None).unwrap();
        assert_eq!(candidate.tags.album.as_deref(), Some("The Album"));
        assert_eq!(candidate.tags.album_artist.as_deref(), Some("Artist"));
        assert_eq!(candidate.tags.track_number, Some(1));
        assert_eq!(candidate.tags.disc_number, None);
        assert!(!candidate.found_by_isrc);
        assert_eq!(candidate.tags.isrc, None);

        let ranks: Vec<i32> = recording["releases"]
            .as_array()
            .unwrap()
            .iter()
            .map(release_rank)
            .collect();
        assert_eq!(ranks, [-5, 10, 50, 70, 10, -30]);
    }

    #[test]
    fn a_recording_that_is_on_no_release_has_no_album() {
        let recording = json!({
            "title": "Title",
            "artist-credit": [
                {"name": "Daft Punk", "joinphrase": " feat. "},
                {"name": "Pharrell Williams"}
            ],
            "length": 200000,
            "first-release-date": "2013-04-19",
            "isrcs": ["USQX91300108"]
        });

        let candidate = candidate_from(&recording, None).unwrap();
        assert_eq!(candidate.tags.artist, "Daft Punk feat. Pharrell Williams");
        assert_eq!(candidate.tags.album, None);
        assert_eq!(candidate.tags.album_artist, None);
        assert_eq!(candidate.tags.year.as_deref(), Some("2013"));
        assert_eq!(candidate.tags.isrc.as_deref(), Some("USQX91300108"));
        assert_eq!(candidate.release_rank, i32::MIN);
        assert!(candidate.cover_urls.is_empty());
    }

    #[test]
    fn what_is_not_a_recording_of_a_song_is_left_out() {
        assert_eq!(candidates_from(&json!({"error": "busy"}), None), []);
        assert_eq!(candidates_from(&json!({"recordings": []}), None), []);
        // No title, no artist, or a video
        let answer = json!({"recordings": [
            {"artist-credit": [{"name": "Artist"}]},
            {"title": "Title"},
            {"title": "Title", "artist-credit": [{"name": "Artist"}], "video": true},
        ]});
        assert_eq!(candidates_from(&answer, None), []);
    }

    #[test]
    fn searches_are_written_without_the_syntax_of_the_search_engine() {
        assert_eq!(
            lucene_query("Stupeflip vite !!! (feat. Cadillac)", Some("Stupeflip")).as_deref(),
            Some("recording:\"Stupeflip vite\" AND artist:(Stupeflip)")
        );
        assert_eq!(
            lucene_query("Funk Star [Extended Mix]", None).as_deref(),
            Some("recording:\"Funk Star\"")
        );
        assert_eq!(
            lucene_query("What's \"Up\"? AND/OR: more", Some("AC/DC & Friends")).as_deref(),
            Some("recording:\"What's Up more\" AND artist:(AC DC Friends)")
        );
        assert_eq!(lucene_query("!!!", Some("Artist")), None);
        assert_eq!(
            lucene_query("Title", Some("???")).as_deref(),
            Some("recording:\"Title\"")
        );
    }

    #[test]
    fn identifiers_are_checked_before_they_are_searched() {
        assert_eq!(valid_isrc("FR0Z21000064").as_deref(), Some("FR0Z21000064"));
        assert_eq!(
            valid_isrc("fr-0z2-10-00064").as_deref(),
            Some("FR0Z21000064")
        );
        assert_eq!(valid_isrc("FR0Z2100006"), None);
        assert_eq!(valid_isrc("FR0Z21000064 OR *"), None);
        assert_eq!(valid_isrc(""), None);
    }

    #[test]
    fn genres_are_the_tags_that_several_users_gave() {
        assert_eq!(
            genre_of(&json!([{"count": 1, "name": "rock"}, {"count": 4, "name": "hip hop"}]))
                .as_deref(),
            Some("Hip Hop")
        );
        assert_eq!(genre_of(&json!([{"count": 1, "name": "non-music"}])), None);
        assert_eq!(genre_of(&json!([])), None);
        assert_eq!(genre_of(&json!(null)), None);
    }
}
