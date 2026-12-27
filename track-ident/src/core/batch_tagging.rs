//! Recognize a batch of audio files, and write what is known about the song
//! of each of them (title, artist, album, release year, genre, cover art...)
//! to its tags. This is shared by the `tag` subcommand and by the GUI.
//!
//! Shazam tells which song a file is. What it found is checked against what
//! the file tells itself (its name and its tags), then looked up in the
//! other sources (see `metadata_sources`), which know more about the song.
//! A song that the file contradicts, and that no source confirms, is not
//! written: the file is reported as one to check.
//!
//! The files that are tagged can be renamed after their song as well (see
//! `file_renaming`).

use gettextrs::gettext;
use log::{debug, warn};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::core::fingerprinting::algorithm::SignatureGenerator;
use crate::core::fingerprinting::communication::{
    obtain_raw_cover_image, recognize_song_from_signature,
};
use crate::core::fingerprinting::signature_format::DecodedSignature;
use crate::core::http_task::{is_no_match_error, is_rate_limit_error, song_from_response};
use crate::core::metadata_sources::{
    Evidence, MetadataSource, TrackQuery, Wanted, best_candidate, same_album,
};
use crate::core::thread_messages::spawn_big_thread;
use crate::utils::file_renaming;
use crate::utils::tag_writer::{self, TAGGABLE_EXTENSIONS, TrackTags};
use crate::utils::track_matching::FileHints;

/// What the tags that come from Shazam alone are said to come from
pub const SHAZAM_SOURCE_NAME: &str = "Shazam";

/// How many times a recognition request is sent before the batch gives up,
/// when Shazam can't be reached or answers that we are rate-limited
const MAX_REQUEST_ATTEMPTS: u32 = 4;

/// The side of the square cover that is asked for instead of the thumbnail
/// that Shazam links to
const COVER_SIDE_PIXELS: u32 = 1200;

#[derive(Debug, Clone)]
pub struct BatchOptions {
    /// Recognize the files and report what would be written, without
    /// changing any of them
    pub dry_run: bool,
    /// Only fill in the tags that a file doesn't have yet, instead of
    /// replacing them with those of Shazam
    pub keep_existing: bool,
    pub embed_cover: bool,
    /// Don't recognize the files that have a title and an artist already
    pub skip_tagged: bool,
    /// The least time between two requests to Shazam
    pub request_interval: Duration,
    /// How long to wait before asking again once Shazam answered that we are
    /// rate-limited. This is doubled after each further refusal.
    pub rate_limit_pause: Duration,
    /// How long to wait before asking again when Shazam can't be reached
    pub network_retry_pause: Duration,
    /// Write the song that Shazam found even when the name or the tags of
    /// the file tell another one, instead of reporting the file as one to
    /// check
    pub accept_mismatch: bool,
    /// The files that this is done for when `accept_mismatch` is not set:
    /// those that the user looked at and chose to tag anyway
    pub accepted_files: HashSet<PathBuf>,
    /// Name each file that is tagged after its song, as `Artist - Title`,
    /// with the extension that it has and in the directory where it is.
    /// The version that the file told and that the title doesn't is kept,
    /// as in `Artist - Title (Extended Mix)`.
    pub rename: bool,
}

impl BatchOptions {
    pub fn with_interval(request_interval: Duration) -> Self {
        BatchOptions {
            dry_run: false,
            keep_existing: false,
            embed_cover: true,
            skip_tagged: false,
            request_interval,
            rate_limit_pause: Duration::from_secs(60),
            network_retry_pause: Duration::from_secs(5),
            accept_mismatch: false,
            accepted_files: HashSet::new(),
            rename: false,
        }
    }
}

/// What became of the name of a file that was tagged
#[derive(Debug, Clone, PartialEq)]
pub enum Renaming {
    /// The file has the name that it had: renaming was not asked for, or
    /// the file was named after its song already
    Unchanged,
    /// The path that the file has now
    RenamedTo(PathBuf),
    /// The tags were written, but the file could not be renamed, for the
    /// given reason
    Failed(String),
}

/// What happened to one file of the batch
#[derive(Debug, Clone, PartialEq)]
pub enum FileOutcome {
    /// The tags were written to the file
    Tagged(Arc<TrackTags>, Renaming),
    /// The tags that would be written, in a dry run
    Identified(Arc<TrackTags>),
    /// Left as it is, as it has a title and an artist (see `skip_tagged`)
    AlreadyTagged,
    /// Left as it is: the song that Shazam found, given here, is not the one
    /// that the name or the tags of the file tell, and no source knows the
    /// song that they tell. The text tells what doesn't match.
    NeedsReview(Arc<TrackTags>, String),
    NoMatch,
    Failed(String),
    /// The batch was stopped while this file was being processed
    Cancelled,
}

#[derive(Debug, Clone, PartialEq)]
pub enum BatchEvent {
    /// The file at this index of the batch is being processed
    Started(usize),
    /// The request for the file at this index failed for the given reason,
    /// and is sent again after the given time
    Retrying(usize, String, Duration),
    Finished(usize, FileOutcome),
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct BatchSummary {
    pub tagged: usize,
    pub identified: usize,
    pub already_tagged: usize,
    /// The files that were left as they are for the user to check
    pub needs_review: usize,
    /// The files, among those that were tagged, that could not be renamed
    pub not_renamed: usize,
    pub no_match: usize,
    pub failed: usize,
    /// The files that were not processed, because the batch was stopped or
    /// because Shazam kept being unreachable
    pub remaining: usize,
}

impl BatchSummary {
    /// Whether every file of the batch has the tags of its song, and its
    /// name when the files were to be renamed
    pub fn is_complete(&self) -> bool {
        self.needs_review == 0
            && self.not_renamed == 0
            && self.no_match == 0
            && self.failed == 0
            && self.remaining == 0
    }

    /// A sentence telling how many files had each outcome, leaving out the
    /// outcomes that no file had
    pub fn describe(&self, dry_run: bool) -> String {
        let mut parts = vec![if dry_run {
            gettext("%s recognized").replace("%s", &self.identified.to_string())
        } else {
            gettext("%s tagged").replace("%s", &self.tagged.to_string())
        }];
        for (count, text) in [
            (self.already_tagged, gettext("%s already tagged")),
            (self.needs_review, gettext("%s to check")),
            (self.not_renamed, gettext("%s not renamed")),
            (self.no_match, gettext("%s not recognized")),
            (self.failed, gettext("%s failed")),
            (self.remaining, gettext("%s not processed")),
        ] {
            if count > 0 {
                parts.push(text.replace("%s", &count.to_string()));
            }
        }
        parts.join(", ")
    }

    fn count(&mut self, outcome: &FileOutcome) {
        match outcome {
            FileOutcome::Tagged(_, renaming) => {
                self.tagged += 1;
                self.not_renamed += usize::from(matches!(renaming, Renaming::Failed(_)));
            }
            FileOutcome::Identified(_) => self.identified += 1,
            FileOutcome::AlreadyTagged => self.already_tagged += 1,
            FileOutcome::NeedsReview(..) => self.needs_review += 1,
            FileOutcome::NoMatch => self.no_match += 1,
            FileOutcome::Failed(_) => self.failed += 1,
            // Counted with the files that remain
            FileOutcome::Cancelled => {}
        }
    }
}

/// Where the batch gets what it writes from: Shazam, or a stand-in for it in
/// the tests
#[allow(async_fn_in_trait)]
pub trait Recognizer {
    /// The JSON response of Shazam for a signature
    async fn recognize(&self, signature: &DecodedSignature) -> Result<Value, Box<dyn Error>>;

    /// The response that was received for this signature earlier, if any,
    /// which is used instead of asking Shazam again
    fn remembered_response(&self, _signature: &DecodedSignature) -> Option<Value> {
        None
    }

    async fn download_cover(&self, url: &str) -> Result<Vec<u8>, Box<dyn Error>>;
}

pub struct ShazamRecognizer {
    session: soup::Session,
    /// The responses received so far, by the data-URI of their signature.
    /// The same file gives the same signature, so a file that was recognized
    /// in a dry run is tagged afterwards without another request.
    responses: RefCell<HashMap<String, Value>>,
}

impl ShazamRecognizer {
    pub fn new() -> Self {
        use soup::prelude::SessionExt;

        let session = soup::Session::new();
        session.set_timeout(20);
        session.set_idle_timeout(2);
        ShazamRecognizer {
            session,
            responses: RefCell::new(HashMap::new()),
        }
    }
}

impl Recognizer for ShazamRecognizer {
    async fn recognize(&self, signature: &DecodedSignature) -> Result<Value, Box<dyn Error>> {
        let response = recognize_song_from_signature(&self.session, signature).await?;

        if let Ok(signature_uri) = signature.encode_to_uri() {
            self.responses
                .borrow_mut()
                .insert(signature_uri, response.clone());
        }
        Ok(response)
    }

    fn remembered_response(&self, signature: &DecodedSignature) -> Option<Value> {
        let signature_uri = signature.encode_to_uri().ok()?;
        self.responses.borrow().get(&signature_uri).cloned()
    }

    async fn download_cover(&self, url: &str) -> Result<Vec<u8>, Box<dyn Error>> {
        obtain_raw_cover_image(&self.session, url).await
    }
}

/// The files to tag for the paths that the user gave: each file as it is, and
/// the audio files that each directory contains, at any depth, sorted by name.
pub fn collect_audio_files(inputs: &[PathBuf]) -> Vec<PathBuf> {
    let mut files = vec![];
    for input in inputs {
        if input.is_dir() {
            collect_from_directory(input, &mut files);
        } else {
            // A file that is missing or isn't audio is reported when its
            // turn comes, with the other failures
            files.push(input.clone());
        }
    }
    files
}

fn collect_from_directory(directory: &Path, files: &mut Vec<PathBuf>) {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) => {
            warn!("Could not list {}: {}", directory.display(), error);
            return;
        }
    };
    let mut entries: Vec<std::fs::DirEntry> = entries.flatten().collect();
    entries.sort_by_key(|entry| entry.file_name());

    for entry in entries {
        // The type of the entry itself: a link to a directory is not
        // followed, as it could lead back to one of its parents
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if file_type.is_dir() {
            collect_from_directory(&path, files);
        } else if has_taggable_extension(&path) && path.is_file() {
            files.push(path);
        }
    }
}

fn has_taggable_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            TAGGABLE_EXTENSIONS
                .iter()
                .any(|taggable| extension.eq_ignore_ascii_case(taggable))
        })
}

/// Recognize each of FILES in turn and write its tags, calling ON_EVENT as
/// the batch progresses. The batch ends early once SHOULD_STOP returns true,
/// or when Shazam keeps being unreachable.
///
/// The songs are looked up in each of SOURCES in turn, and the first that
/// knows a song is the one whose tags are written. Without sources, the
/// tags are those of Shazam.
///
/// The decoding and the writing of the files run in other threads, so that
/// this can be awaited from the thread of the GUI.
pub async fn tag_files<R: Recognizer>(
    recognizer: &R,
    sources: &[&dyn MetadataSource],
    files: &[PathBuf],
    options: &BatchOptions,
    mut on_event: impl FnMut(BatchEvent),
    should_stop: impl Fn() -> bool,
) -> BatchSummary {
    let mut summary = BatchSummary::default();
    let mut last_request: Option<Instant> = None;

    for (index, path) in files.iter().enumerate() {
        if should_stop() {
            summary.remaining = files.len() - index;
            break;
        }
        on_event(BatchEvent::Started(index));

        let (outcome, goes_on) = match tag_file(
            recognizer,
            sources,
            (index, path),
            options,
            &mut last_request,
            &mut on_event,
            &should_stop,
        )
        .await
        {
            Step::Done(outcome) => (outcome, true),
            Step::Stop(outcome) => (outcome, false),
        };

        debug!("{}: {:?}", path.display(), outcome);
        summary.count(&outcome);
        let was_cancelled = outcome == FileOutcome::Cancelled;
        on_event(BatchEvent::Finished(index, outcome));

        if !goes_on {
            summary.remaining = files.len() - index - 1 + usize::from(was_cancelled);
            break;
        }
    }
    summary
}

/// Whether the batch goes on after a file
enum Step {
    Done(FileOutcome),
    Stop(FileOutcome),
}

async fn tag_file<R: Recognizer>(
    recognizer: &R,
    sources: &[&dyn MetadataSource],
    (index, path): (usize, &Path),
    options: &BatchOptions,
    last_request: &mut Option<Instant>,
    on_event: &mut impl FnMut(BatchEvent),
    should_stop: &impl Fn() -> bool,
) -> Step {
    // Check that the file can be tagged before asking Shazam about it, so
    // that no request is spent on a file that would be left as it is

    let path_buf = path.to_path_buf();
    let info = match run_in_thread(move || tag_writer::read_info(&path_buf)).await {
        Ok(info) => info,
        Err(error) => return Step::Done(FileOutcome::Failed(error)),
    };
    if options.skip_tagged && info.has_title_and_artist() {
        return Step::Done(FileOutcome::AlreadyTagged);
    }

    let path_buf = path.to_path_buf();
    let signature = match run_in_thread(move || {
        SignatureGenerator::make_signature_from_file(&path_buf)
    })
    .await
    {
        Ok(signature) => signature,
        Err(error) => return Step::Done(FileOutcome::Failed(error)),
    };

    // Ask Shazam, no more often than the request interval allows

    let mut failed_attempts = 0;
    let response = loop {
        if let Some(response) = recognizer.remembered_response(&signature) {
            break response;
        }
        if let Some(last_request) = last_request {
            let next_request = *last_request + options.request_interval;
            if !pause_until(next_request, should_stop).await {
                return Step::Stop(FileOutcome::Cancelled);
            }
        }
        *last_request = Some(Instant::now());

        let error = match recognizer.recognize(&signature).await {
            Ok(response) => break response,
            Err(error) => error,
        };
        failed_attempts += 1;
        if failed_attempts >= MAX_REQUEST_ATTEMPTS {
            return Step::Stop(FileOutcome::Failed(error.to_string()));
        }
        let pause = if is_rate_limit_error(&*error) {
            options.rate_limit_pause * 2u32.pow(failed_attempts - 1)
        } else {
            options.network_retry_pause * failed_attempts
        };
        on_event(BatchEvent::Retrying(index, error.to_string(), pause));
        if !pause_until(Instant::now() + pause, should_stop).await {
            return Step::Stop(FileOutcome::Cancelled);
        }
    };

    let recognized = match song_from_response(&response) {
        Ok(song) => Some(TrackTags {
            title: song.song_name,
            artist: song.artist_name,
            album: song.album_name,
            year: song.release_year,
            genre: song.genre,
            isrc: response["track"]["isrc"].as_str().map(str::to_string),
            source: SHAZAM_SOURCE_NAME.to_string(),
            ..TrackTags::default()
        }),
        Err(error) if is_no_match_error(&*error) => None,
        Err(error) => return Step::Done(FileOutcome::Failed(error.to_string())),
    };

    // What the file tells about its song, to check what was found against

    let hints = FileHints::new(path, info.title.clone(), info.artist.clone());
    let is_accepted = options.accept_mismatch || options.accepted_files.contains(path);

    let found = match recognized {
        Some(recognized) if is_accepted || hints.agrees_with(&recognized.title) => {
            look_up(sources, recognized, info.duration).await
        }
        // Shazam found another song than the one that the file tells, or
        // no song: the sources may know the song that the file tells
        recognized => match look_up_hints(sources, &hints, info.duration).await {
            Some(found) => found,
            None => {
                return Step::Done(match recognized {
                    Some(recognized) => {
                        let reason = match hints.title() {
                            Some(title) => {
                                gettext("The song found doesn't match \"%s\"").replace("%s", title)
                            }
                            None => gettext("The song found doesn't match the file"),
                        };
                        FileOutcome::NeedsReview(Arc::new(recognized), reason)
                    }
                    None => FileOutcome::NoMatch,
                });
            }
        },
    };
    let mut tags = found.tags;

    if options.dry_run {
        return Step::Done(FileOutcome::Identified(Arc::new(tags)));
    }

    if options.embed_cover {
        for cover in &found.covers {
            tags.cover = match cover {
                CoverFrom::Shazam => download_cover(recognizer, &response).await,
                CoverFrom::Source(source, url) => {
                    download_source_cover(sources[*source], url).await
                }
            };
            if tags.cover.is_some() {
                break;
            }
        }
    }

    let tags = Arc::new(tags);
    let tags_to_write = tags.clone();
    let path_buf = path.to_path_buf();
    let keep_existing = options.keep_existing;
    if let Err(error) =
        run_in_thread(move || tag_writer::write_tags(&path_buf, &tags_to_write, keep_existing))
            .await
    {
        return Step::Done(FileOutcome::Failed(error));
    }

    let renaming = if options.rename {
        // The name is the one of the song that the tags of the file tell
        // now: the title and the artist that it had are still there when
        // the existing tags are kept
        let (artist, mut title) = if keep_existing {
            (
                info.artist.unwrap_or_else(|| tags.artist.clone()),
                info.title.unwrap_or_else(|| tags.title.clone()),
            )
        } else {
            (tags.artist.clone(), tags.title.clone())
        };
        // The version that the name or the tags of the file told, which the
        // title of the song that was found may leave out
        for version in hints.versions_missing_from(&title) {
            title.push_str(&format!(" ({})", version));
        }
        let path_buf = path.to_path_buf();
        match run_in_thread(move || file_renaming::rename_after_song(&path_buf, &artist, &title))
            .await
        {
            Ok(Some(new_path)) => Renaming::RenamedTo(new_path),
            Ok(None) => Renaming::Unchanged,
            Err(error) => Renaming::Failed(error),
        }
    } else {
        Renaming::Unchanged
    };
    Step::Done(FileOutcome::Tagged(tags, renaming))
}

/// The tags to write to a file, and where to get its cover from
struct Found {
    /// Without the cover
    tags: TrackTags,
    /// Where the cover can be downloaded from, the best choice first
    covers: Vec<CoverFrom>,
}

enum CoverFrom {
    /// The cover that the response of Shazam links to
    Shazam,
    /// A URL of the source at this index of the sources
    Source(usize, String),
}

/// What the first of SOURCES that knows the song that Shazam RECOGNIZED
/// tells about it, completed with what only Shazam tells. These are the tags
/// of Shazam when no source knows the song.
async fn look_up(
    sources: &[&dyn MetadataSource],
    recognized: TrackTags,
    duration: Option<Duration>,
) -> Found {
    let query = TrackQuery {
        title: recognized.title.clone(),
        artist: Some(recognized.artist.clone()),
        isrc: recognized.isrc.clone(),
    };
    let wanted = Wanted {
        title: &recognized.title,
        artist: Some(&recognized.artist),
        duration,
        evidence: Evidence::Recognized,
    };

    for (index, source) in sources.iter().enumerate() {
        let candidates = match source.find(&query).await {
            Ok(candidates) => candidates,
            Err(error) => {
                warn!("Could not look a song up on {}: {}", source.name(), error);
                continue;
            }
        };
        let Some(candidate) = best_candidate(&candidates, &wanted) else {
            debug!(
                "{} doesn't know {} - {}",
                source.name(),
                recognized.artist,
                recognized.title
            );
            continue;
        };

        let mut covers: Vec<CoverFrom> = candidate
            .cover_urls
            .iter()
            .map(|url| CoverFrom::Source(index, url.clone()))
            .collect();
        // The cover of Shazam is the one of the album that it tells. When
        // the source tells the same album, that cover comes first: it is
        // always a clean square image, which a scan of a sleeve may not be.
        let is_same_album = match (&candidate.tags.album, &recognized.album) {
            (Some(album), Some(recognized_album)) => same_album(album, recognized_album),
            (None, _) => true,
            (Some(_), None) => false,
        };
        if is_same_album {
            covers.insert(0, CoverFrom::Shazam);
        } else {
            covers.push(CoverFrom::Shazam);
        }

        let known = candidate.tags.clone();
        return Found {
            tags: TrackTags {
                album: known.album.or(recognized.album),
                year: known.year.or(recognized.year),
                // The genre of Shazam is one of a short list, where the
                // sources may have anything that their users wrote
                genre: recognized.genre.or(known.genre),
                isrc: known.isrc.or(recognized.isrc),
                ..known
            },
            covers,
        };
    }

    Found {
        tags: recognized,
        covers: vec![CoverFrom::Shazam],
    }
}

/// What the first of SOURCES that knows the song that the name or the tags
/// of a file tell (its HINTS) tells about it, if any does without a doubt
async fn look_up_hints(
    sources: &[&dyn MetadataSource],
    hints: &FileHints,
    duration: Option<Duration>,
) -> Option<Found> {
    for (title, artist) in hints.searches() {
        let query = TrackQuery {
            title: title.clone(),
            artist: artist.clone(),
            isrc: None,
        };
        let wanted = Wanted {
            title: &title,
            artist: artist.as_deref(),
            duration,
            evidence: Evidence::FileOnly,
        };

        for (index, source) in sources.iter().enumerate() {
            let candidates = match source.find(&query).await {
                Ok(candidates) => candidates,
                Err(error) => {
                    warn!("Could not look a song up on {}: {}", source.name(), error);
                    continue;
                }
            };
            if let Some(candidate) = best_candidate(&candidates, &wanted) {
                return Some(Found {
                    tags: candidate.tags.clone(),
                    covers: candidate
                        .cover_urls
                        .iter()
                        .map(|url| CoverFrom::Source(index, url.clone()))
                        .collect(),
                });
            }
        }
    }
    None
}

/// The cover that SOURCE has at URL, or `None` when it has none there or
/// when what is there is not an image
async fn download_source_cover(source: &dyn MetadataSource, url: &str) -> Option<Vec<u8>> {
    match source.download_cover(url).await {
        Ok(cover) if tag_writer::is_supported_cover(&cover) => Some(cover),
        Ok(_) => {
            debug!("{} is not a JPEG or PNG image", url);
            None
        }
        Err(error) => {
            debug!("Could not download the cover art from {}: {}", url, error);
            None
        }
    }
}

/// Download the cover art of the song that RESPONSE describes, in a higher
/// resolution than the thumbnail that it links to when there is one. The
/// other tags are worth writing without it, so a cover that can't be
/// downloaded is logged and left out.
async fn download_cover<R: Recognizer>(recognizer: &R, response: &Value) -> Option<Vec<u8>> {
    let images = &response["track"]["images"];
    let url = match (&images["coverarthq"], &images["coverart"]) {
        (Value::String(url), _) | (_, Value::String(url)) => url,
        _ => return None,
    };

    if let Some(larger_url) = larger_cover_url(url) {
        match recognizer.download_cover(&larger_url).await {
            Ok(cover) if tag_writer::is_supported_cover(&cover) => return Some(cover),
            Ok(_) => debug!("{} is not an image, trying {}", larger_url, url),
            Err(error) => debug!(
                "Could not download {}: {}, trying {}",
                larger_url, error, url
            ),
        }
    }
    match recognizer.download_cover(url).await {
        Ok(cover) if tag_writer::is_supported_cover(&cover) => Some(cover),
        Ok(_) => {
            warn!("The cover art at {} is not a JPEG or PNG image", url);
            None
        }
        Err(error) => {
            warn!("Could not download the cover art from {}: {}", url, error);
            None
        }
    }
}

/// The covers that Shazam links to are hosted by Apple, with the size of the
/// thumbnail as the name of the file, as in `.../cover.jpg/400x400cc.jpg`.
/// This is the URL of the same cover in the size that we embed, or `None`
/// when URL doesn't end with a size.
fn larger_cover_url(url: &str) -> Option<String> {
    let (directory, file_name) = url.rsplit_once('/')?;
    let (stem, extension) = file_name.rsplit_once('.')?;

    let (width, rest) = stem.split_once('x')?;
    let height = rest.trim_end_matches(|character: char| character.is_ascii_lowercase());
    let is_number = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    if !is_number(width) || !is_number(height) {
        return None;
    }

    // `bb` fits the image in the given size, where `cc` would crop it
    Some(format!(
        "{directory}/{COVER_SIDE_PIXELS}x{COVER_SIDE_PIXELS}bb.{extension}"
    ))
}

/// Run WORK in another thread and wait for what it returns, without blocking
/// the main loop of the thread that awaits it
async fn run_in_thread<T, E>(
    work: impl FnOnce() -> Result<T, E> + Send + 'static,
) -> Result<T, String>
where
    T: Send + 'static,
    E: ToString,
{
    let (result_tx, result_rx) = async_channel::bounded(1);
    spawn_big_thread(move || {
        // Errors are sent as text, as `Box<dyn Error>` can't change thread
        let _ = result_tx.send_blocking(work().map_err(|error| error.to_string()));
    });
    match result_rx.recv().await {
        Ok(result) => result,
        // The sender was dropped without sending: the thread panicked
        Err(_) => Err(gettext(
            "An unexpected error occurred while reading the file",
        )),
    }
}

/// Wait until DEADLINE, and return whether the batch goes on: this returns
/// false as soon as SHOULD_STOP does.
async fn pause_until(deadline: Instant, should_stop: &impl Fn() -> bool) -> bool {
    loop {
        if should_stop() {
            return false;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return true;
        }
        glib::timeout_future(remaining.min(Duration::from_millis(200))).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::metadata_sources::TrackCandidate;
    use crate::utils::tag_writer::test_files::*;
    use serde_json::json;
    use std::cell::Cell;
    use std::collections::VecDeque;

    /// What the stand-in for Shazam answers to a recognition request
    #[derive(Clone, Copy)]
    enum Answer {
        Song,
        /// The same song, with the identifier of its recording
        SongWithIsrc,
        NoMatch,
        RateLimited,
        Unreachable,
    }

    /// A stand-in for Shazam, that gives its answers in turn and repeats the
    /// last of them
    struct FakeRecognizer {
        answers: RefCell<VecDeque<Answer>>,
        requests: Cell<usize>,
        /// The URLs that covers were asked from
        cover_requests: RefCell<Vec<String>>,
        /// Whether the larger size of the covers can be downloaded
        has_larger_covers: bool,
    }

    impl FakeRecognizer {
        fn new(answers: Vec<Answer>) -> Self {
            FakeRecognizer {
                answers: RefCell::new(answers.into()),
                requests: Cell::new(0),
                cover_requests: RefCell::new(vec![]),
                has_larger_covers: true,
            }
        }
    }

    const COVER_URL: &str = "https://covers.example/Music/v4/cover.jpg/400x400cc.jpg";
    const LARGER_COVER_URL: &str = "https://covers.example/Music/v4/cover.jpg/1200x1200bb.jpg";

    impl Recognizer for FakeRecognizer {
        async fn recognize(&self, _signature: &DecodedSignature) -> Result<Value, Box<dyn Error>> {
            self.requests.set(self.requests.get() + 1);

            let mut answers = self.answers.borrow_mut();
            let answer = if answers.len() > 1 {
                answers.pop_front().unwrap()
            } else {
                answers[0]
            };

            match answer {
                Answer::Song | Answer::SongWithIsrc => {
                    let mut response = json!({
                        "track": {
                            "key": "123",
                            "title": "Title",
                            "subtitle": "Artist",
                            "genres": {"primary": "Pop"},
                            "images": {"coverart": COVER_URL},
                            "sections": [{
                                "type": "SONG",
                                "metadata": [
                                    {"title": "Album", "text": "Album"},
                                    {"title": "Released", "text": "2014"}
                                ]
                            }]
                        }
                    });
                    if matches!(answer, Answer::SongWithIsrc) {
                        response["track"]["isrc"] = json!("GBAAA1400001");
                    }
                    Ok(response)
                }
                Answer::NoMatch => Ok(json!({"matches": []})),
                Answer::RateLimited => Err(Box::new(std::io::Error::new(
                    std::io::ErrorKind::QuotaExceeded,
                    "Your IP has been rate-limited",
                ))),
                Answer::Unreachable => Err("Could not connect".into()),
            }
        }

        async fn download_cover(&self, url: &str) -> Result<Vec<u8>, Box<dyn Error>> {
            self.cover_requests.borrow_mut().push(url.to_string());
            if url == LARGER_COVER_URL && !self.has_larger_covers {
                return Err("HTTP error while fetching song cover: 404".into());
            }
            Ok(PNG_COVER.to_vec())
        }
    }

    /// Options that don't make the tests wait
    fn options() -> BatchOptions {
        BatchOptions {
            rate_limit_pause: Duration::ZERO,
            network_retry_pause: Duration::ZERO,
            ..BatchOptions::with_interval(Duration::ZERO)
        }
    }

    /// WAV files with the given names, in a new directory
    fn wav_files(directory_name: &str, names: &[&str]) -> Vec<PathBuf> {
        let directory = scratch_directory(directory_name);
        names
            .iter()
            .map(|name| {
                let path = directory.join(name);
                write_wav(&path);
                path
            })
            .collect()
    }

    fn remove_directory_of(files: &[PathBuf]) {
        std::fs::remove_dir_all(files[0].parent().unwrap()).unwrap();
    }

    /// Run a batch that has no other source than Shazam to its end, and
    /// return its summary with its events
    fn run_batch(
        recognizer: &FakeRecognizer,
        files: &[PathBuf],
        options: &BatchOptions,
        should_stop: impl Fn(&[BatchEvent]) -> bool,
    ) -> (BatchSummary, Vec<BatchEvent>) {
        run_batch_with(recognizer, &[], files, options, should_stop)
    }

    fn run_batch_with(
        recognizer: &FakeRecognizer,
        sources: &[&dyn MetadataSource],
        files: &[PathBuf],
        options: &BatchOptions,
        should_stop: impl Fn(&[BatchEvent]) -> bool,
    ) -> (BatchSummary, Vec<BatchEvent>) {
        let events = RefCell::new(vec![]);
        // A main context of its own, so that tests running in parallel don't
        // compete for the default one
        let context = glib::MainContext::new();
        let summary = context
            .with_thread_default(|| {
                context.block_on(tag_files(
                    recognizer,
                    sources,
                    files,
                    options,
                    |event| events.borrow_mut().push(event),
                    || should_stop(&events.borrow()),
                ))
            })
            .unwrap();
        (summary, events.into_inner())
    }

    fn outcomes(events: &[BatchEvent]) -> Vec<&FileOutcome> {
        events
            .iter()
            .filter_map(|event| match event {
                BatchEvent::Finished(_, outcome) => Some(outcome),
                _ => None,
            })
            .collect()
    }

    fn title_of(path: &Path) -> Option<String> {
        use lofty::file::TaggedFileExt;
        use lofty::tag::Accessor;

        let tagged_file = lofty::read_from_path(path).unwrap();
        let tag = tagged_file.primary_tag()?;
        tag.title().map(|title| title.into_owned())
    }

    #[test]
    fn each_file_is_recognized_and_tagged_with_the_larger_cover() {
        let files = wav_files("batch-tagged", &["a.wav", "b.wav"]);
        let recognizer = FakeRecognizer::new(vec![Answer::Song]);

        let (summary, events) = run_batch(&recognizer, &files, &options(), |_| false);

        assert_eq!(
            summary,
            BatchSummary {
                tagged: 2,
                ..BatchSummary::default()
            }
        );
        assert!(summary.is_complete());

        let expected_tags = Arc::new(TrackTags {
            title: "Title".to_string(),
            artist: "Artist".to_string(),
            album: Some("Album".to_string()),
            year: Some("2014".to_string()),
            genre: Some("Pop".to_string()),
            cover: Some(PNG_COVER.to_vec()),
            source: "Shazam".to_string(),
            ..TrackTags::default()
        });
        assert_eq!(
            events,
            [
                BatchEvent::Started(0),
                BatchEvent::Finished(
                    0,
                    FileOutcome::Tagged(expected_tags.clone(), Renaming::Unchanged)
                ),
                BatchEvent::Started(1),
                BatchEvent::Finished(1, FileOutcome::Tagged(expected_tags, Renaming::Unchanged)),
            ]
        );
        assert_eq!(
            *recognizer.cover_requests.borrow(),
            [LARGER_COVER_URL, LARGER_COVER_URL]
        );
        for path in &files {
            assert_eq!(title_of(path).as_deref(), Some("Title"));
        }
        remove_directory_of(&files);
    }

    #[test]
    fn the_thumbnail_is_embedded_when_the_larger_cover_is_missing() {
        let files = wav_files("batch-thumbnail", &["a.wav"]);
        let mut recognizer = FakeRecognizer::new(vec![Answer::Song]);
        recognizer.has_larger_covers = false;

        let (summary, events) = run_batch(&recognizer, &files, &options(), |_| false);

        assert_eq!(summary.tagged, 1);
        assert_eq!(
            *recognizer.cover_requests.borrow(),
            [LARGER_COVER_URL, COVER_URL]
        );
        let FileOutcome::Tagged(tags, _) = outcomes(&events)[0] else {
            panic!("{:?}", events);
        };
        assert_eq!(tags.cover.as_deref(), Some(PNG_COVER));
        remove_directory_of(&files);
    }

    #[test]
    fn a_dry_run_changes_no_file_and_downloads_no_cover() {
        let files = wav_files("batch-dry-run", &["a.wav"]);
        let untagged = std::fs::read(&files[0]).unwrap();
        let recognizer = FakeRecognizer::new(vec![Answer::Song]);
        let options = BatchOptions {
            dry_run: true,
            ..options()
        };

        let (summary, events) = run_batch(&recognizer, &files, &options, |_| false);

        assert_eq!(
            summary,
            BatchSummary {
                identified: 1,
                ..BatchSummary::default()
            }
        );
        let FileOutcome::Identified(tags) = outcomes(&events)[0] else {
            panic!("{:?}", events);
        };
        assert_eq!(tags.title, "Title");
        assert_eq!(tags.cover, None);
        assert!(recognizer.cover_requests.borrow().is_empty());
        assert_eq!(std::fs::read(&files[0]).unwrap(), untagged);
        remove_directory_of(&files);
    }

    #[test]
    fn the_cover_is_left_out_when_asked_to() {
        let files = wav_files("batch-no-cover", &["a.wav"]);
        let recognizer = FakeRecognizer::new(vec![Answer::Song]);
        let options = BatchOptions {
            embed_cover: false,
            ..options()
        };

        let (summary, _) = run_batch(&recognizer, &files, &options, |_| false);

        assert_eq!(summary.tagged, 1);
        assert!(recognizer.cover_requests.borrow().is_empty());
        assert_eq!(title_of(&files[0]).as_deref(), Some("Title"));
        remove_directory_of(&files);
    }

    #[test]
    fn tagged_files_are_skipped_without_asking_shazam() {
        let files = wav_files("batch-skip-tagged", &["1.wav", "2.wav"]);
        let mut tags = TrackTags {
            title: "My title".to_string(),
            artist: "My artist".to_string(),
            ..TrackTags::default()
        };
        tag_writer::write_tags(&files[0], &tags, false).unwrap();
        // A title alone doesn't make a file tagged
        tags.artist = String::new();
        tag_writer::write_tags(&files[1], &tags, false).unwrap();

        let recognizer = FakeRecognizer::new(vec![Answer::Song]);
        let options = BatchOptions {
            skip_tagged: true,
            ..options()
        };
        let (summary, events) = run_batch(&recognizer, &files, &options, |_| false);

        assert_eq!(
            summary,
            BatchSummary {
                tagged: 1,
                already_tagged: 1,
                ..BatchSummary::default()
            }
        );
        assert!(summary.is_complete());
        assert_eq!(outcomes(&events)[0], &FileOutcome::AlreadyTagged);
        assert_eq!(recognizer.requests.get(), 1);
        assert_eq!(title_of(&files[0]).as_deref(), Some("My title"));
        assert_eq!(title_of(&files[1]).as_deref(), Some("Title"));
        remove_directory_of(&files);
    }

    #[test]
    fn unknown_songs_and_unreadable_files_do_not_stop_the_batch() {
        let files = wav_files("batch-failures", &["1.wav", "2.wav"]);
        let directory = files[0].parent().unwrap().to_path_buf();
        let not_audio = directory.join("not-audio.mp3");
        std::fs::write(&not_audio, "not audio").unwrap();
        let untagged = std::fs::read(&files[0]).unwrap();

        let all_files = [
            not_audio.clone(),
            directory.join("missing.wav"),
            files[0].clone(),
            files[1].clone(),
        ];
        let recognizer = FakeRecognizer::new(vec![Answer::NoMatch, Answer::Song]);
        let (summary, events) = run_batch(&recognizer, &all_files, &options(), |_| false);

        assert_eq!(
            summary,
            BatchSummary {
                tagged: 1,
                no_match: 1,
                failed: 2,
                ..BatchSummary::default()
            }
        );
        assert!(!summary.is_complete());

        let outcomes = outcomes(&events);
        assert!(
            matches!(outcomes[0], FileOutcome::Failed(_)),
            "{:?}",
            outcomes
        );
        assert!(
            matches!(outcomes[1], FileOutcome::Failed(_)),
            "{:?}",
            outcomes
        );
        assert_eq!(outcomes[2], &FileOutcome::NoMatch);
        assert!(
            matches!(outcomes[3], FileOutcome::Tagged(..)),
            "{:?}",
            outcomes
        );

        // Shazam is not asked about the files that can't be tagged
        assert_eq!(recognizer.requests.get(), 2);
        assert_eq!(std::fs::read(&not_audio).unwrap(), b"not audio");
        assert_eq!(std::fs::read(&files[0]).unwrap(), untagged);
        remove_directory_of(&files);
    }

    #[test]
    fn a_request_is_sent_again_after_a_refusal() {
        let files = wav_files("batch-retry", &["a.wav"]);
        let recognizer =
            FakeRecognizer::new(vec![Answer::RateLimited, Answer::Unreachable, Answer::Song]);

        let (summary, events) = run_batch(&recognizer, &files, &options(), |_| false);

        assert_eq!(summary.tagged, 1);
        assert_eq!(recognizer.requests.get(), 3);
        assert_eq!(
            events[..3],
            [
                BatchEvent::Started(0),
                BatchEvent::Retrying(
                    0,
                    "Your IP has been rate-limited".to_string(),
                    Duration::ZERO
                ),
                BatchEvent::Retrying(0, "Could not connect".to_string(), Duration::ZERO),
            ]
        );
        remove_directory_of(&files);
    }

    #[test]
    fn the_pause_grows_with_each_refusal() {
        let files = wav_files("batch-pauses", &["a.wav"]);
        let recognizer = FakeRecognizer::new(vec![
            Answer::RateLimited,
            Answer::RateLimited,
            Answer::Unreachable,
            Answer::Song,
        ]);
        let options = BatchOptions {
            rate_limit_pause: Duration::from_millis(2),
            network_retry_pause: Duration::from_millis(1),
            ..options()
        };

        let (_, events) = run_batch(&recognizer, &files, &options, |_| false);

        let pauses: Vec<Duration> = events
            .iter()
            .filter_map(|event| match event {
                BatchEvent::Retrying(_, _, pause) => Some(*pause),
                _ => None,
            })
            .collect();
        assert_eq!(
            pauses,
            [
                Duration::from_millis(2),
                Duration::from_millis(4),
                Duration::from_millis(3)
            ]
        );
        remove_directory_of(&files);
    }

    #[test]
    fn the_batch_stops_when_shazam_keeps_refusing() {
        let files = wav_files("batch-gives-up", &["a.wav", "b.wav", "c.wav"]);
        let recognizer = FakeRecognizer::new(vec![Answer::Song, Answer::RateLimited]);

        let (summary, events) = run_batch(&recognizer, &files, &options(), |_| false);

        assert_eq!(
            summary,
            BatchSummary {
                tagged: 1,
                failed: 1,
                remaining: 1,
                ..BatchSummary::default()
            }
        );
        assert!(!summary.is_complete());
        // One request for the first file, then as many as allowed for the second
        assert_eq!(recognizer.requests.get(), 1 + MAX_REQUEST_ATTEMPTS as usize);
        assert_eq!(
            outcomes(&events)[1],
            &FileOutcome::Failed("Your IP has been rate-limited".to_string())
        );
        // The third file is not started
        assert!(!events.contains(&BatchEvent::Started(2)));
        assert_eq!(title_of(&files[2]), None);
        remove_directory_of(&files);
    }

    #[test]
    fn the_batch_stops_when_asked_to() {
        let files = wav_files("batch-stopped", &["a.wav", "b.wav", "c.wav"]);
        let recognizer = FakeRecognizer::new(vec![Answer::Song]);

        // Stop once the first file is done
        let (summary, events) = run_batch(&recognizer, &files, &options(), |events| {
            events
                .iter()
                .any(|event| matches!(event, BatchEvent::Finished(..)))
        });

        assert_eq!(
            summary,
            BatchSummary {
                tagged: 1,
                remaining: 2,
                ..BatchSummary::default()
            }
        );
        assert_eq!(events.len(), 2);
        assert_eq!(recognizer.requests.get(), 1);
        remove_directory_of(&files);
    }

    #[test]
    fn stopping_while_waiting_for_shazam_leaves_the_file_as_it_is() {
        let files = wav_files("batch-stopped-waiting", &["a.wav", "b.wav"]);
        let recognizer = FakeRecognizer::new(vec![Answer::Song]);
        let options = BatchOptions {
            request_interval: Duration::from_secs(3600),
            ..options()
        };

        // Stop once the second file waits for its turn to be recognized
        let (summary, events) = run_batch(&recognizer, &files, &options, |events| {
            events.contains(&BatchEvent::Started(1))
        });

        assert_eq!(
            summary,
            BatchSummary {
                tagged: 1,
                remaining: 1,
                ..BatchSummary::default()
            }
        );
        assert_eq!(
            events.last(),
            Some(&BatchEvent::Finished(1, FileOutcome::Cancelled))
        );
        assert_eq!(recognizer.requests.get(), 1);
        assert_eq!(title_of(&files[1]), None);
        remove_directory_of(&files);
    }

    #[test]
    fn requests_are_spaced_by_the_request_interval() {
        let files = wav_files("batch-interval", &["a.wav", "b.wav", "c.wav"]);
        let recognizer = FakeRecognizer::new(vec![Answer::NoMatch]);
        let options = BatchOptions {
            request_interval: Duration::from_millis(300),
            ..options()
        };

        let start = Instant::now();
        let (summary, _) = run_batch(&recognizer, &files, &options, |_| false);

        assert_eq!(summary.no_match, 3);
        // Two intervals between three requests
        assert!(start.elapsed() >= Duration::from_millis(600));
        remove_directory_of(&files);
    }

    #[test]
    fn a_remembered_response_is_used_instead_of_a_request() {
        /// Remembers the responses, as the recognizer of Shazam does
        struct Remembering {
            inner: FakeRecognizer,
            response: RefCell<Option<Value>>,
        }

        impl Recognizer for Remembering {
            async fn recognize(
                &self,
                signature: &DecodedSignature,
            ) -> Result<Value, Box<dyn Error>> {
                let response = self.inner.recognize(signature).await?;
                *self.response.borrow_mut() = Some(response.clone());
                Ok(response)
            }

            fn remembered_response(&self, _signature: &DecodedSignature) -> Option<Value> {
                self.response.borrow().clone()
            }

            async fn download_cover(&self, url: &str) -> Result<Vec<u8>, Box<dyn Error>> {
                self.inner.download_cover(url).await
            }
        }

        let files = wav_files("batch-remembered", &["a.wav"]);
        let recognizer = Remembering {
            inner: FakeRecognizer::new(vec![Answer::Song]),
            response: RefCell::new(None),
        };
        // An interval that the second batch would wait for, if it asked
        let options = BatchOptions {
            request_interval: Duration::from_secs(3600),
            ..options()
        };
        let preview = BatchOptions {
            dry_run: true,
            ..options.clone()
        };
        let run = |options: &BatchOptions| {
            let context = glib::MainContext::new();
            context
                .with_thread_default(|| {
                    context.block_on(tag_files(
                        &recognizer,
                        &[],
                        &files,
                        options,
                        |_| {},
                        || false,
                    ))
                })
                .unwrap()
        };

        // A preview, then the tagging of the same file
        assert_eq!(run(&preview).identified, 1);
        assert_eq!(run(&options).tagged, 1);

        assert_eq!(recognizer.inner.requests.get(), 1);
        assert_eq!(title_of(&files[0]).as_deref(), Some("Title"));
        remove_directory_of(&files);
    }

    #[test]
    fn directories_give_their_audio_files_at_any_depth() {
        let root = scratch_directory("batch-collect");
        let nested = root.join("album").join("disc 1");
        std::fs::create_dir_all(&nested).unwrap();
        for file in [
            root.join("b.MP3"),
            root.join("a.flac"),
            root.join("cover.jpg"),
            root.join("notes.txt"),
            root.join("video.mp4"),
            root.join("no_extension"),
            nested.join("02.ogg"),
            nested.join("01.m4a"),
        ] {
            std::fs::write(file, "").unwrap();
        }
        let single = root.join("notes.txt");
        let missing = root.join("missing.mp3");

        assert_eq!(
            collect_audio_files(std::slice::from_ref(&root)),
            [
                root.join("a.flac"),
                nested.join("01.m4a"),
                nested.join("02.ogg"),
                root.join("b.MP3"),
            ]
        );
        // The files that are given by name are kept, to be reported
        assert_eq!(
            collect_audio_files(&[single.clone(), missing.clone(), nested.clone()]),
            [
                single,
                missing,
                nested.join("01.m4a"),
                nested.join("02.ogg")
            ]
        );
        assert!(collect_audio_files(&[]).is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_larger_cover_has_the_url_of_the_thumbnail_with_another_size() {
        assert_eq!(
            larger_cover_url(COVER_URL).as_deref(),
            Some(LARGER_COVER_URL)
        );
        assert_eq!(
            larger_cover_url("https://covers.example/a/b.png/800x600bb.png").as_deref(),
            Some("https://covers.example/a/b.png/1200x1200bb.png")
        );
        assert_eq!(
            larger_cover_url("https://covers.example/a/400x400.jpg").as_deref(),
            Some("https://covers.example/a/1200x1200bb.jpg")
        );
        // URLs that don't end with a size are left alone
        for url in [
            "https://covers.example/a/cover.jpg",
            "https://covers.example/a/x400cc.jpg",
            "https://covers.example/a/400xcc.jpg",
            "https://covers.example/a/400x400",
            "https://covers.example/a/box.jpg",
            "not a url",
            "",
        ] {
            assert_eq!(larger_cover_url(url), None, "{url}");
        }
    }

    /// A stand-in for a source such as MusicBrainz, that answers the
    /// searches for a title with the candidates that it has for it
    struct FakeSource {
        candidates: Vec<TrackCandidate>,
        is_unreachable: bool,
        has_covers: bool,
        queries: RefCell<Vec<TrackQuery>>,
        cover_requests: RefCell<Vec<String>>,
    }

    impl FakeSource {
        fn new(candidates: Vec<TrackCandidate>) -> Self {
            FakeSource {
                candidates,
                is_unreachable: false,
                has_covers: true,
                queries: RefCell::new(vec![]),
                cover_requests: RefCell::new(vec![]),
            }
        }
    }

    impl MetadataSource for FakeSource {
        fn name(&self) -> &'static str {
            "Fake source"
        }

        fn find<'a>(
            &'a self,
            query: &'a TrackQuery,
        ) -> crate::core::metadata_sources::SourceFuture<
            'a,
            Result<Vec<TrackCandidate>, Box<dyn Error>>,
        > {
            Box::pin(async move {
                self.queries.borrow_mut().push(query.clone());
                if self.is_unreachable {
                    return Err("Could not connect".into());
                }
                Ok(self.candidates.clone())
            })
        }

        fn download_cover<'a>(
            &'a self,
            url: &'a str,
        ) -> crate::core::metadata_sources::SourceFuture<'a, Result<Vec<u8>, Box<dyn Error>>>
        {
            Box::pin(async move {
                self.cover_requests.borrow_mut().push(url.to_string());
                if !self.has_covers {
                    return Err("No cover (HTTP status 404)".into());
                }
                Ok(JPEG_COVER.to_vec())
            })
        }
    }

    const SOURCE_COVER_URL: &str = "https://source.example/release/front";

    /// What a source knows about a song, on an album called ALBUM. The
    /// files of the tests last 3 seconds.
    fn candidate(title: &str, artist: &str, album: &str, seconds: u64) -> TrackCandidate {
        TrackCandidate {
            tags: TrackTags {
                title: title.to_string(),
                artist: artist.to_string(),
                album: Some(album.to_string()),
                album_artist: Some(artist.to_string()),
                year: Some("2013".to_string()),
                genre: Some("Disco".to_string()),
                track_number: Some(3),
                track_total: Some(12),
                isrc: Some("FR0Z21000064".to_string()),
                source: "Fake source".to_string(),
                ..TrackTags::default()
            },
            length: Some(Duration::from_secs(seconds)),
            cover_urls: vec![SOURCE_COVER_URL.to_string()],
            ..TrackCandidate::default()
        }
    }

    fn tagged(outcome: &FileOutcome) -> &TrackTags {
        match outcome {
            FileOutcome::Tagged(tags, _) => tags,
            other => panic!("Not tagged: {:?}", other),
        }
    }

    fn renaming(outcome: &FileOutcome) -> &Renaming {
        match outcome {
            FileOutcome::Tagged(_, renaming) => renaming,
            other => panic!("Not tagged: {:?}", other),
        }
    }

    fn file_names(directory: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn the_files_that_are_tagged_are_renamed_after_their_song() {
        let files = wav_files("batch-rename", &["1.wav", "2.wav", "Artist - Title.wav"]);
        let directory = files[0].parent().unwrap().to_path_buf();
        let recognizer = FakeRecognizer::new(vec![Answer::NoMatch, Answer::Song]);
        let options = BatchOptions {
            rename: true,
            ..options()
        };

        let (summary, events) = run_batch(&recognizer, &files, &options, |_| false);

        assert_eq!(
            summary,
            BatchSummary {
                tagged: 2,
                no_match: 1,
                ..BatchSummary::default()
            }
        );
        // The name of the song is taken already: no file is replaced
        assert_eq!(
            renaming(outcomes(&events)[1]),
            &Renaming::RenamedTo(directory.join("Artist - Title (2).wav"))
        );
        assert_eq!(renaming(outcomes(&events)[2]), &Renaming::Unchanged);
        // A file that is not tagged keeps its name
        assert_eq!(
            file_names(&directory),
            ["1.wav", "Artist - Title (2).wav", "Artist - Title.wav"]
        );
        assert_eq!(
            title_of(&directory.join("Artist - Title (2).wav")).as_deref(),
            Some("Title")
        );

        // The file that was renamed agrees with its song when the batch is
        // run again, and keeps its name
        let renamed = [directory.join("Artist - Title (2).wav")];
        let (summary, events) = run_batch(&recognizer, &renamed, &options, |_| false);
        assert!(summary.is_complete());
        assert_eq!(renaming(outcomes(&events)[0]), &Renaming::Unchanged);
        remove_directory_of(&files);
    }

    #[test]
    fn the_version_that_a_file_told_is_kept_in_its_new_name() {
        let files = wav_files(
            "batch-rename-version",
            &[
                "Title [Extended Mix] [2294576225].wav",
                "01 - artist - title (feat. Other) (Live).wav",
                MISNAMED_FILE,
            ],
        );
        let directory = files[0].parent().unwrap().to_path_buf();
        let recognizer = FakeRecognizer::new(vec![Answer::Song]);
        let options = BatchOptions {
            rename: true,
            accept_mismatch: true,
            ..options()
        };

        let (summary, _) = run_batch(&recognizer, &files, &options, |_| false);

        assert_eq!(summary.tagged, 3);
        assert_eq!(
            file_names(&directory),
            [
                "Artist - Title (Extended Mix).wav",
                "Artist - Title (Live).wav",
                // The file told another song: its version is not the one
                // of the song that it was tagged with
                "Artist - Title.wav",
            ]
        );
        // The tags have the title as it was found
        assert_eq!(
            title_of(&directory.join("Artist - Title (Extended Mix).wav")).as_deref(),
            Some("Title")
        );

        // The names stay when the batch is run again
        let renamed = collect_audio_files(std::slice::from_ref(&directory));
        let (summary, events) = run_batch(&recognizer, &renamed, &options, |_| false);
        assert_eq!(summary.tagged, 3);
        for outcome in outcomes(&events) {
            assert_eq!(renaming(outcome), &Renaming::Unchanged);
        }
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn no_file_is_renamed_unless_asked_to_or_in_a_dry_run() {
        let files = wav_files("batch-rename-not", &["1.wav", "2.wav"]);
        let directory = files[0].parent().unwrap().to_path_buf();
        let recognizer = FakeRecognizer::new(vec![Answer::Song]);

        let dry_run = BatchOptions {
            rename: true,
            dry_run: true,
            ..options()
        };
        let (summary, _) = run_batch(&recognizer, &files[..1], &dry_run, |_| false);
        assert_eq!(summary.identified, 1);

        let (summary, _) = run_batch(&recognizer, &files[1..], &options(), |_| false);
        assert_eq!(summary.tagged, 1);

        assert_eq!(file_names(&directory), ["1.wav", "2.wav"]);
        remove_directory_of(&files);
    }

    #[test]
    fn a_file_that_keeps_its_tags_is_named_after_them() {
        let files = wav_files("batch-rename-kept", &["1.wav"]);
        let directory = files[0].parent().unwrap().to_path_buf();
        // A title of its own, and no artist
        let tags = TrackTags {
            title: "My title".to_string(),
            ..TrackTags::default()
        };
        tag_writer::write_tags(&files[0], &tags, false).unwrap();
        let recognizer = FakeRecognizer::new(vec![Answer::Song]);
        let options = BatchOptions {
            rename: true,
            keep_existing: true,
            accept_mismatch: true,
            ..options()
        };

        let (summary, _) = run_batch(&recognizer, &files, &options, |_| false);

        assert_eq!(summary.tagged, 1);
        assert_eq!(file_names(&directory), ["Artist - My title.wav"]);
        assert_eq!(
            title_of(&directory.join("Artist - My title.wav")).as_deref(),
            Some("My title")
        );
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_file_that_cannot_be_renamed_is_tagged_and_reported() {
        let summary = BatchSummary {
            tagged: 2,
            not_renamed: 1,
            ..BatchSummary::default()
        };
        assert!(!summary.is_complete());
        assert_eq!(summary.describe(false), "2 tagged, 1 not renamed");

        let mut counted = BatchSummary::default();
        let tags = Arc::new(TrackTags::default());
        counted.count(&FileOutcome::Tagged(
            tags.clone(),
            Renaming::Failed("Access is denied".to_string()),
        ));
        counted.count(&FileOutcome::Tagged(
            tags,
            Renaming::RenamedTo(PathBuf::from("Artist - Title.mp3")),
        ));
        assert_eq!(counted, summary);
    }

    #[test]
    fn a_source_completes_what_shazam_knows() {
        let files = wav_files("batch-source", &["a.wav"]);
        let recognizer = FakeRecognizer::new(vec![Answer::Song]);
        let source = FakeSource::new(vec![
            candidate("Another title", "Artist", "Album", 3),
            candidate("Title", "Artist", "Album", 3),
        ]);

        let (summary, events) =
            run_batch_with(&recognizer, &[&source], &files, &options(), |_| false);

        assert_eq!(summary.tagged, 1);
        assert_eq!(
            tagged(outcomes(&events)[0]),
            &TrackTags {
                title: "Title".to_string(),
                artist: "Artist".to_string(),
                album: Some("Album".to_string()),
                album_artist: Some("Artist".to_string()),
                // The year of the release that the album is taken from
                year: Some("2013".to_string()),
                // The genre is the one of Shazam
                genre: Some("Pop".to_string()),
                track_number: Some(3),
                track_total: Some(12),
                disc_number: None,
                isrc: Some("FR0Z21000064".to_string()),
                cover: Some(PNG_COVER.to_vec()),
                source: "Fake source".to_string(),
            }
        );
        assert_eq!(
            *source.queries.borrow(),
            [TrackQuery {
                title: "Title".to_string(),
                artist: Some("Artist".to_string()),
                isrc: None,
            }]
        );
        // The album is the one of Shazam, so the cover is too
        assert_eq!(*recognizer.cover_requests.borrow(), [LARGER_COVER_URL]);
        assert!(source.cover_requests.borrow().is_empty());

        use lofty::file::TaggedFileExt;
        use lofty::tag::{Accessor, ItemKey};
        let tagged_file = lofty::read_from_path(&files[0]).unwrap();
        let tag = tagged_file.primary_tag().unwrap();
        assert_eq!(tag.get_string(ItemKey::AlbumArtist), Some("Artist"));
        assert_eq!(tag.get_string(ItemKey::Isrc), Some("FR0Z21000064"));
        assert_eq!(tag.track(), Some(3));
        assert_eq!(tag.track_total(), Some(12));
        assert_eq!(tag.disk(), None);
        remove_directory_of(&files);
    }

    #[test]
    fn the_cover_of_another_album_comes_from_the_source() {
        let files = wav_files("batch-source-cover", &["a.wav", "b.wav"]);
        let recognizer = FakeRecognizer::new(vec![Answer::Song]);
        let mut source = FakeSource::new(vec![candidate("Title", "Artist", "First Album", 3)]);

        let (_, events) =
            run_batch_with(&recognizer, &[&source], &files[..1], &options(), |_| false);
        let tags = tagged(outcomes(&events)[0]);
        assert_eq!(tags.album.as_deref(), Some("First Album"));
        assert_eq!(tags.cover.as_deref(), Some(JPEG_COVER));
        assert_eq!(*source.cover_requests.borrow(), [SOURCE_COVER_URL]);
        assert!(recognizer.cover_requests.borrow().is_empty());

        // The cover of Shazam is better than none
        source.has_covers = false;
        let (_, events) =
            run_batch_with(&recognizer, &[&source], &files[1..], &options(), |_| false);
        assert_eq!(
            tagged(outcomes(&events)[0]).cover.as_deref(),
            Some(PNG_COVER)
        );
        remove_directory_of(&files);
    }

    #[test]
    fn the_tags_are_those_of_shazam_when_no_source_knows_the_song() {
        let files = wav_files("batch-source-unknown", &["a.wav", "b.wav", "c.wav"]);
        let recognizer = FakeRecognizer::new(vec![Answer::Song]);

        let unknown = FakeSource::new(vec![candidate("Something else", "Artist", "Album", 3)]);
        // The same song in another version, which lasts longer
        let other_version = FakeSource::new(vec![candidate("Title", "Artist", "Album", 400)]);
        let mut unreachable = FakeSource::new(vec![candidate("Title", "Artist", "Album", 3)]);
        unreachable.is_unreachable = true;

        for (file, source) in files.iter().zip([&unknown, &other_version, &unreachable]) {
            let (summary, events) = run_batch_with(
                &recognizer,
                &[source],
                std::slice::from_ref(file),
                &options(),
                |_| false,
            );
            assert!(summary.is_complete());
            let tags = tagged(outcomes(&events)[0]);
            assert_eq!(tags.source, "Shazam");
            assert_eq!(tags.album.as_deref(), Some("Album"));
            assert_eq!(tags.track_number, None);
            assert_eq!(source.queries.borrow().len(), 1);
        }
        remove_directory_of(&files);
    }

    #[test]
    fn the_next_source_is_asked_when_one_does_not_know_the_song() {
        let files = wav_files("batch-sources", &["a.wav"]);
        let recognizer = FakeRecognizer::new(vec![Answer::Song]);
        let first = FakeSource::new(vec![]);
        let second = FakeSource::new(vec![candidate("Title", "Artist", "Other Album", 3)]);
        let third = FakeSource::new(vec![candidate("Title", "Artist", "Third Album", 3)]);

        let (_, events) = run_batch_with(
            &recognizer,
            &[&first, &second, &third],
            &files,
            &options(),
            |_| false,
        );

        assert_eq!(
            tagged(outcomes(&events)[0]).album.as_deref(),
            Some("Other Album")
        );
        assert_eq!(first.queries.borrow().len(), 1);
        // The cover is asked from the source that knows the song
        assert_eq!(*second.cover_requests.borrow(), [SOURCE_COVER_URL]);
        assert!(third.queries.borrow().is_empty());
        remove_directory_of(&files);
    }

    const MISNAMED_FILE: &str = "Funk Star [Extended Mix] [2294576225].wav";

    #[test]
    fn a_song_that_the_name_of_the_file_contradicts_is_left_to_check() {
        let files = wav_files("batch-mismatch", &[MISNAMED_FILE, "a.wav"]);
        let untouched = std::fs::read(&files[0]).unwrap();
        let recognizer = FakeRecognizer::new(vec![Answer::Song]);
        // The source knows the song that Shazam found, which is not asked
        // for, and a song by the name of the file that lasts much longer
        let source = FakeSource::new(vec![
            candidate("Title", "Artist", "Album", 3),
            candidate("Funk Star", "Someone", "Album", 300),
        ]);

        let (summary, events) =
            run_batch_with(&recognizer, &[&source], &files, &options(), |_| false);

        assert_eq!(
            summary,
            BatchSummary {
                tagged: 1,
                needs_review: 1,
                ..BatchSummary::default()
            }
        );
        assert!(!summary.is_complete());
        assert_eq!(summary.describe(false), "1 tagged, 1 to check");

        match outcomes(&events)[0] {
            FileOutcome::NeedsReview(tags, reason) => {
                assert_eq!(tags.title, "Title");
                assert_eq!(tags.artist, "Artist");
                assert_eq!(tags.source, "Shazam");
                assert_eq!(
                    reason,
                    "The song found doesn't match \"Funk Star [Extended Mix]\""
                );
            }
            other => panic!("{:?}", other),
        }
        assert_eq!(
            *source.queries.borrow(),
            [
                TrackQuery {
                    title: "Funk Star [Extended Mix]".to_string(),
                    artist: None,
                    isrc: None,
                },
                // The other file
                TrackQuery {
                    title: "Title".to_string(),
                    artist: Some("Artist".to_string()),
                    isrc: None,
                },
            ]
        );
        // Nothing was written to the file, and no cover was downloaded for it
        assert_eq!(std::fs::read(&files[0]).unwrap(), untouched);
        assert_eq!(recognizer.cover_requests.borrow().len(), 1);
        remove_directory_of(&files);
    }

    #[test]
    fn the_tags_of_the_file_raise_the_alarm_like_its_name() {
        let files = wav_files("batch-mismatch-tags", &["a.wav", "b.wav"]);
        let mut tags = TrackTags {
            title: "Funk Star".to_string(),
            artist: "Someone".to_string(),
            ..TrackTags::default()
        };
        tag_writer::write_tags(&files[0], &tags, false).unwrap();
        // A title that says the same as what Shazam finds
        tags.title = "TITLE (Radio Edit)".to_string();
        tag_writer::write_tags(&files[1], &tags, false).unwrap();
        let recognizer = FakeRecognizer::new(vec![Answer::Song]);

        let (summary, events) = run_batch(&recognizer, &files, &options(), |_| false);

        assert_eq!(summary.needs_review, 1);
        assert_eq!(summary.tagged, 1);
        assert!(matches!(
            outcomes(&events)[0],
            FileOutcome::NeedsReview(_, reason)
                if reason == "The song found doesn't match \"Funk Star\""
        ));
        assert_eq!(title_of(&files[0]).as_deref(), Some("Funk Star"));
        assert_eq!(title_of(&files[1]).as_deref(), Some("Title"));
        remove_directory_of(&files);
    }

    #[test]
    fn the_tags_that_a_wrong_recognition_wrote_do_not_confirm_it() {
        let files = wav_files("batch-mismatch-mistagged", &[MISNAMED_FILE]);
        // The file was tagged with the song that Shazam finds for it
        let tags = TrackTags {
            title: "Title".to_string(),
            artist: "Artist".to_string(),
            ..TrackTags::default()
        };
        tag_writer::write_tags(&files[0], &tags, false).unwrap();
        let recognizer = FakeRecognizer::new(vec![Answer::Song]);

        let (summary, events) = run_batch(&recognizer, &files, &options(), |_| false);

        assert_eq!(summary.needs_review, 1);
        assert!(matches!(
            outcomes(&events)[0],
            FileOutcome::NeedsReview(_, reason)
                if reason == "The song found doesn't match \"Funk Star [Extended Mix]\""
        ));
        remove_directory_of(&files);
    }

    #[test]
    fn a_mismatch_is_reported_in_a_dry_run_too() {
        let files = wav_files("batch-mismatch-dry-run", &[MISNAMED_FILE]);
        let recognizer = FakeRecognizer::new(vec![Answer::Song]);
        let options = BatchOptions {
            dry_run: true,
            ..options()
        };

        let (summary, _) = run_batch(&recognizer, &files, &options, |_| false);

        assert_eq!(summary.needs_review, 1);
        assert_eq!(summary.describe(true), "0 recognized, 1 to check");
        remove_directory_of(&files);
    }

    #[test]
    fn a_mismatch_that_the_user_accepts_is_tagged() {
        let files = wav_files(
            "batch-mismatch-accepted",
            &[MISNAMED_FILE, "Other Song.wav"],
        );
        let recognizer = FakeRecognizer::new(vec![Answer::Song]);

        // One file
        let accept_first = BatchOptions {
            accepted_files: HashSet::from([files[0].clone()]),
            ..options()
        };
        let (summary, _) = run_batch(&recognizer, &files, &accept_first, |_| false);
        assert_eq!(
            summary,
            BatchSummary {
                tagged: 1,
                needs_review: 1,
                ..BatchSummary::default()
            }
        );
        assert_eq!(title_of(&files[0]).as_deref(), Some("Title"));
        assert_eq!(title_of(&files[1]), None);

        // All of them
        let accept_all = BatchOptions {
            accept_mismatch: true,
            ..options()
        };
        let (summary, _) = run_batch(&recognizer, &files[1..], &accept_all, |_| false);
        assert!(summary.is_complete());
        assert_eq!(title_of(&files[1]).as_deref(), Some("Title"));
        remove_directory_of(&files);
    }

    #[test]
    fn a_source_that_knows_the_song_of_the_file_corrects_shazam() {
        let files = wav_files(
            "batch-corrected",
            &[MISNAMED_FILE, "Someone - Funk Star.wav"],
        );
        let recognizer = FakeRecognizer::new(vec![Answer::Song, Answer::NoMatch]);
        let source = FakeSource::new(vec![
            candidate("Title", "Artist", "Album", 3),
            candidate("Funk Star", "Someone", "Funk Album", 300),
            candidate("Funk Star (Extended Mix)", "Someone", "Funk Album", 4),
        ]);

        let (summary, events) =
            run_batch_with(&recognizer, &[&source], &files, &options(), |_| false);

        assert!(summary.is_complete());
        assert_eq!(summary.tagged, 2);
        // Shazam found another song for the first file, and none for the
        // second one
        for outcome in outcomes(&events) {
            let tags = tagged(outcome);
            assert_eq!(tags.title, "Funk Star (Extended Mix)");
            assert_eq!(tags.artist, "Someone");
            assert_eq!(tags.album.as_deref(), Some("Funk Album"));
            assert_eq!(tags.source, "Fake source");
            // The cover of the song that Shazam found is not the one
            assert_eq!(tags.cover.as_deref(), Some(JPEG_COVER));
        }
        assert_eq!(
            source.queries.borrow()[1],
            TrackQuery {
                title: "Funk Star".to_string(),
                artist: Some("Someone".to_string()),
                isrc: None,
            }
        );
        assert!(recognizer.cover_requests.borrow().is_empty());
        assert_eq!(
            title_of(&files[0]).as_deref(),
            Some("Funk Star (Extended Mix)")
        );
        remove_directory_of(&files);
    }

    #[test]
    fn a_song_that_shazam_does_not_know_is_not_guessed_from_a_vague_name() {
        let files = wav_files("batch-not-guessed", &["Funk Star.wav", "a.wav"]);
        let recognizer = FakeRecognizer::new(vec![Answer::NoMatch]);
        // Two artists have a song of that name and of that length
        let source = FakeSource::new(vec![
            candidate("Funk Star", "Someone", "Album", 3),
            candidate("Funk Star", "Another Artist", "Album", 3),
        ]);

        let (summary, _) = run_batch_with(&recognizer, &[&source], &files, &options(), |_| false);

        assert_eq!(summary.no_match, 2);
        // A file whose name tells nothing is not searched for
        assert_eq!(source.queries.borrow().len(), 1);
        assert_eq!(title_of(&files[0]), None);
        remove_directory_of(&files);
    }

    #[test]
    fn the_identifier_that_shazam_gives_is_passed_to_the_sources() {
        let files = wav_files("batch-isrc", &["a.wav", "b.wav"]);
        let recognizer = FakeRecognizer::new(vec![Answer::SongWithIsrc]);
        let source = FakeSource::new(vec![]);

        let (_, events) =
            run_batch_with(&recognizer, &[&source], &files[..1], &options(), |_| false);

        assert_eq!(
            source.queries.borrow()[0].isrc.as_deref(),
            Some("GBAAA1400001")
        );
        // It is written to the file, even when no source knows the song
        let tags = tagged(outcomes(&events)[0]);
        assert_eq!(tags.source, "Shazam");
        assert_eq!(tags.isrc.as_deref(), Some("GBAAA1400001"));

        // The identifier of the source is the one of the recording that it
        // answered with
        let source = FakeSource::new(vec![candidate("Title", "Artist", "Album", 3)]);
        let (_, events) =
            run_batch_with(&recognizer, &[&source], &files[1..], &options(), |_| false);
        assert_eq!(
            tagged(outcomes(&events)[0]).isrc.as_deref(),
            Some("FR0Z21000064")
        );
        remove_directory_of(&files);
    }

    #[test]
    fn the_summary_leaves_out_what_did_not_happen() {
        let summary = BatchSummary {
            tagged: 3,
            no_match: 1,
            ..BatchSummary::default()
        };
        assert_eq!(summary.describe(false), "3 tagged, 1 not recognized");

        let summary = BatchSummary {
            identified: 2,
            already_tagged: 4,
            failed: 1,
            remaining: 5,
            ..BatchSummary::default()
        };
        assert_eq!(
            summary.describe(true),
            "2 recognized, 4 already tagged, 1 failed, 5 not processed"
        );
    }
}
