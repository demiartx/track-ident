//! The page of the main window that recognizes a batch of audio files and
//! writes their tags.

use adw::prelude::*;
use gettextrs::gettext;
use log::{error, info};
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::core::batch_tagging::{
    BatchEvent, BatchOptions, FileOutcome, Renaming, ShazamRecognizer, collect_audio_files,
    tag_files,
};
use crate::core::metadata_sources::MetadataSource;
use crate::core::musicbrainz::MusicBrainz;
use crate::core::preferences::PreferencesInterface;
use crate::utils::tag_writer::{TAGGABLE_EXTENSIONS, TrackTags};

/// The request interval of a new installation, used when the preferences
/// don't tell one
const DEFAULT_REQUEST_INTERVAL_SECS: u64 = 8;

/// One line of the list of files, kept in the model of the list as a
/// `glib::BoxedAnyObject`
#[derive(Clone)]
struct FileRow {
    path: PathBuf,
    status: String,
    /// "Artist - Title", once the file is recognized
    song: String,
    /// The album and the year of the song
    album: String,
    /// Whether the file has its tags, and is left out of the next batch
    is_tagged: bool,
    /// Whether the box of the file is checked: the files that are not are
    /// left out of the batches, so that nothing is written to them
    is_selected: bool,
    /// Whether the song that was found is not the one that the name or the
    /// tags of the file tell. The box of such a file is unchecked for the
    /// user to look at the song: checking it again is asking for the file
    /// to be tagged with that song.
    is_mismatch: bool,
    /// Whether the status is one that the user has to look at
    is_warning: bool,
    /// What the tooltip of the status tells more than the status
    status_details: String,
}

impl FileRow {
    fn new(path: PathBuf) -> Self {
        FileRow {
            path,
            status: String::new(),
            song: String::new(),
            album: String::new(),
            is_tagged: false,
            is_selected: true,
            is_mismatch: false,
            is_warning: false,
            status_details: String::new(),
        }
    }

    /// Whether the next batch recognizes and tags the file
    fn is_due(&self) -> bool {
        self.is_selected && !self.is_tagged
    }

    fn file_name(&self) -> String {
        match self.path.file_name() {
            Some(file_name) => file_name.to_string_lossy().into_owned(),
            None => self.path.display().to_string(),
        }
    }
}

struct BatchTaggingPage {
    window: adw::ApplicationWindow,
    files_view: gtk::ColumnView,
    files_picker: gtk::FileDialog,
    folder_picker: gtk::FileDialog,
    add_files_button: gtk::Button,
    add_folder_button: gtk::Button,
    select_all_button: gtk::Button,
    clear_button: gtk::Button,
    start_button: gtk::Button,
    options_section: adw::PreferencesGroup,
    dry_run_switch: adw::SwitchRow,
    keep_existing_switch: adw::SwitchRow,
    skip_tagged_switch: adw::SwitchRow,
    embed_cover_switch: adw::SwitchRow,
    musicbrainz_switch: adw::SwitchRow,
    rename_switch: adw::SwitchRow,
    status_label: gtk::Label,
    progress: gtk::ProgressBar,

    /// The lines of the list, as `FileRow`s
    rows: gio::ListStore,
    /// Kept from a batch to the next, as it remembers the answers of Shazam:
    /// tagging after a preview doesn't ask about the same files again
    recognizer: ShazamRecognizer,
    /// Kept as well, for the same reason
    musicbrainz: MusicBrainz,
    preferences_interface: Arc<Mutex<PreferencesInterface>>,

    is_running: Cell<bool>,
    stop_requested: Cell<bool>,
}

pub fn setup_batch_tagging_page(
    builder: &gtk::Builder,
    preferences_interface: Arc<Mutex<PreferencesInterface>>,
) {
    let page = Rc::new(BatchTaggingPage {
        window: builder.object("main_window").unwrap(),
        files_view: builder.object("batch_files_view").unwrap(),
        files_picker: builder.object("batch_files_picker").unwrap(),
        folder_picker: builder.object("batch_folder_picker").unwrap(),
        add_files_button: builder.object("batch_add_files_button").unwrap(),
        add_folder_button: builder.object("batch_add_folder_button").unwrap(),
        select_all_button: builder.object("batch_select_all_button").unwrap(),
        clear_button: builder.object("batch_clear_button").unwrap(),
        start_button: builder.object("batch_start_button").unwrap(),
        options_section: builder.object("batch_options_section").unwrap(),
        dry_run_switch: builder.object("batch_dry_run_switch").unwrap(),
        keep_existing_switch: builder.object("batch_keep_existing_switch").unwrap(),
        skip_tagged_switch: builder.object("batch_skip_tagged_switch").unwrap(),
        embed_cover_switch: builder.object("batch_embed_cover_switch").unwrap(),
        musicbrainz_switch: builder.object("batch_musicbrainz_switch").unwrap(),
        rename_switch: builder.object("batch_rename_switch").unwrap(),
        status_label: builder.object("batch_status_label").unwrap(),
        progress: builder.object("batch_progress").unwrap(),

        rows: gio::ListStore::new::<glib::BoxedAnyObject>(),
        recognizer: ShazamRecognizer::new(),
        musicbrainz: MusicBrainz::new(),
        preferences_interface,

        is_running: Cell::new(false),
        stop_requested: Cell::new(false),
    });

    page.files_view
        .set_model(Some(&gtk::NoSelection::new(Some(page.rows.clone()))));

    let column = |name: &str| -> gtk::ColumnViewColumn { builder.object(name).unwrap() };
    BatchTaggingPage::show_check_boxes(&page, &column("batch_select_column"));
    show_in_column(&column("batch_file_column"), |row| {
        (row.file_name(), row.path.display().to_string(), false)
    });
    show_in_column(&column("batch_status_column"), |row| {
        let tooltip = if row.status_details.is_empty() {
            row.status.clone()
        } else {
            format!("{}\n{}", row.status, row.status_details)
        };
        (row.status.clone(), tooltip, row.is_warning)
    });
    show_in_column(&column("batch_song_column"), |row| {
        (row.song.clone(), row.song.clone(), false)
    });
    show_in_column(&column("batch_album_column"), |row| {
        (row.album.clone(), row.album.clone(), false)
    });

    page.files_picker.set_filters(Some(&audio_file_filters()));

    let page_ptr = page.clone();
    page.add_files_button.connect_clicked(move |_| {
        let page = page_ptr.clone();
        page_ptr.files_picker.open_multiple(
            Some(&page_ptr.window),
            None::<&gio::Cancellable>,
            move |files| page.add_picked(files),
        );
    });

    let page_ptr = page.clone();
    page.add_folder_button.connect_clicked(move |_| {
        let page = page_ptr.clone();
        page_ptr.folder_picker.select_multiple_folders(
            Some(&page_ptr.window),
            None::<&gio::Cancellable>,
            move |folders| page.add_picked(folders),
        );
    });

    let page_ptr = page.clone();
    page.select_all_button.connect_clicked(move |_| {
        // Check every file, unless they all are already. The files whose
        // song has to be looked at are left unchecked: tagging one of them
        // is asked for with its own box.
        let rows: Vec<FileRow> = (0..page_ptr.rows.n_items())
            .map(|position| page_ptr.row(position))
            .collect();
        let select = rows.iter().any(|row| !row.is_selected && !row.is_mismatch);
        let rows: Vec<glib::BoxedAnyObject> = rows
            .into_iter()
            .map(|mut row| {
                if !(select && row.is_mismatch) {
                    row.is_selected = select;
                }
                glib::BoxedAnyObject::new(row)
            })
            .collect();
        page_ptr.rows.splice(0, rows.len() as u32, &rows);
        page_ptr.show_selection();
    });

    let page_ptr = page.clone();
    page.clear_button.connect_clicked(move |_| {
        page_ptr.rows.remove_all();
        page_ptr.progress.set_visible(false);
        page_ptr
            .status_label
            .set_text(&gettext("Add files or a folder to begin"));
        page_ptr.update_buttons();
    });

    let page_ptr = page.clone();
    page.start_button.connect_clicked(move |_| {
        if page_ptr.is_running.get() {
            page_ptr.stop_requested.set(true);
            page_ptr.start_button.set_sensitive(false);
            page_ptr.status_label.set_text(&gettext("Stopping..."));
        } else {
            BatchTaggingPage::start(&page_ptr);
        }
    });

    // What the button does depends on whether this is a preview
    let page_ptr = page.clone();
    page.dry_run_switch
        .connect_active_notify(move |_| page_ptr.update_buttons());
}

impl BatchTaggingPage {
    /// Add the files, or the audio files of the folders, that were picked in
    /// a file dialog to the list
    fn add_picked(&self, picked: Result<gio::ListModel, glib::Error>) {
        let picked = match picked {
            Ok(picked) => picked,
            Err(error) => {
                // Closing the dialog without picking anything is reported
                // as an error too
                info!("No file was picked: {}", error);
                return;
            }
        };

        // A file that has no local path can't be read or written
        let paths: Vec<PathBuf> = (0..picked.n_items())
            .filter_map(|position| picked.item(position).and_downcast::<gio::File>())
            .filter_map(|file| file.path())
            .collect();

        let listed: Vec<PathBuf> = (0..self.rows.n_items())
            .map(|position| self.row(position).path)
            .collect();

        let mut added = 0;
        for path in collect_audio_files(&paths) {
            if !listed.contains(&path) {
                self.rows
                    .append(&glib::BoxedAnyObject::new(FileRow::new(path)));
                added += 1;
            }
        }

        self.show_selection();
        if added == 0 && !paths.is_empty() {
            self.status_label
                .set_text(&gettext("No new audio file was found there"));
        }
    }

    /// Put a check box in each cell of COLUMN, that tells whether the file
    /// of its line is part of the batches
    fn show_check_boxes(page: &Rc<Self>, column: &gtk::ColumnViewColumn) {
        let factory = gtk::SignalListItemFactory::new();

        let page_ptr = page.clone();
        factory.connect_setup(move |_factory, cell| {
            let cell = cell.downcast_ref::<gtk::ColumnViewCell>().unwrap();
            let check_box = gtk::CheckButton::new();
            check_box.set_halign(gtk::Align::Center);
            check_box.set_tooltip_text(Some(&gettext("Recognize and tag this file")));

            // The files of a batch are settled when it starts: the boxes
            // can't be used while one is running, like the buttons that
            // add files
            page_ptr
                .add_files_button
                .bind_property("sensitive", &check_box, "sensitive")
                .sync_create()
                .build();

            // Cells are reused for other lines as the list is scrolled, so
            // the line is looked up when the box is used
            let page = page_ptr.clone();
            let cell_ptr = cell.downgrade();
            check_box.connect_toggled(move |check_box| {
                let item = cell_ptr.upgrade().and_then(|cell| cell.item());
                if let Some(row) = item.and_downcast::<glib::BoxedAnyObject>() {
                    let is_changed = row.borrow::<FileRow>().is_selected != check_box.is_active();
                    if is_changed {
                        row.borrow_mut::<FileRow>().is_selected = check_box.is_active();
                        page.show_selection();
                    }
                }
            });

            cell.set_child(Some(&check_box));
        });

        factory.connect_bind(|_factory, cell| {
            let cell = cell.downcast_ref::<gtk::ColumnViewCell>().unwrap();
            let check_box = cell.child().and_downcast::<gtk::CheckButton>().unwrap();
            let row = cell.item().and_downcast::<glib::BoxedAnyObject>().unwrap();

            let is_selected = row.borrow::<FileRow>().is_selected;
            check_box.set_active(is_selected);
        });

        column.set_factory(Some(&factory));
    }

    /// The number of files whose box is checked
    fn selected_count(&self) -> u32 {
        (0..self.rows.n_items())
            .filter(|position| self.row(*position).is_selected)
            .count() as u32
    }

    /// Tell how many files are checked, after the list or its boxes changed
    fn show_selection(&self) {
        let total = self.rows.n_items();
        let selected = self.selected_count();

        self.status_label.set_text(&if total == 0 {
            gettext("Add files or a folder to begin")
        } else if selected == total {
            gettext("%s files to tag").replace("%s", &total.to_string())
        } else {
            gettext("%s of %s files checked")
                .replacen("%s", &selected.to_string(), 1)
                .replacen("%s", &total.to_string(), 1)
        });
        self.update_buttons();
    }

    fn row(&self, position: u32) -> FileRow {
        self.rows
            .item(position)
            .and_downcast::<glib::BoxedAnyObject>()
            .unwrap()
            .borrow::<FileRow>()
            .clone()
    }

    /// Change the line at POSITION of the list, and display the change
    fn update_row(&self, position: u32, update: impl FnOnce(&mut FileRow)) {
        let mut row = self.row(position);
        update(&mut row);
        self.rows
            .splice(position, 1, &[glib::BoxedAnyObject::new(row)]);
    }

    fn update_buttons(&self) {
        let is_running = self.is_running.get();
        let has_files = self.rows.n_items() > 0;

        self.add_files_button.set_sensitive(!is_running);
        self.add_folder_button.set_sensitive(!is_running);
        self.select_all_button
            .set_sensitive(!is_running && has_files);
        self.clear_button.set_sensitive(!is_running && has_files);
        self.options_section.set_sensitive(!is_running);

        // A batch that is running can be stopped, whatever is checked
        self.start_button
            .set_sensitive(is_running || self.selected_count() > 0);
        self.start_button.set_label(&if is_running {
            gettext("Stop")
        } else if self.dry_run_switch.is_active() {
            gettext("Start preview")
        } else {
            gettext("Start tagging")
        });
        if is_running {
            self.start_button.remove_css_class("suggested-action");
            self.start_button.add_css_class("destructive-action");
        } else {
            self.start_button.remove_css_class("destructive-action");
            self.start_button.add_css_class("suggested-action");
        }
    }

    /// Recognize and tag the files of the list that are checked, and that
    /// don't have their tags yet
    fn start(page: &Rc<Self>) {
        let positions: Vec<u32> = (0..page.rows.n_items())
            .filter(|position| page.row(*position).is_due())
            .collect();
        let files: Vec<PathBuf> = positions
            .iter()
            .map(|position| page.row(*position).path)
            .collect();

        if files.is_empty() {
            page.status_label
                .set_text(&gettext("Every checked file is tagged already"));
            return;
        }

        let request_interval = page
            .preferences_interface
            .lock()
            .unwrap()
            .preferences
            .request_interval_secs_v3
            .unwrap_or(DEFAULT_REQUEST_INTERVAL_SECS);

        let mut options = BatchOptions::with_interval(Duration::from_secs(request_interval));
        options.dry_run = page.dry_run_switch.is_active();
        options.keep_existing = page.keep_existing_switch.is_active();
        options.skip_tagged = page.skip_tagged_switch.is_active();
        options.embed_cover = page.embed_cover_switch.is_active();
        options.rename = page.rename_switch.is_active();
        // The files that were unchecked for their song to be looked at, and
        // that the user checked again
        options.accepted_files = positions
            .iter()
            .map(|position| page.row(*position))
            .filter(|row| row.is_mismatch)
            .map(|row| row.path)
            .collect();
        let use_musicbrainz = page.musicbrainz_switch.is_active();

        for position in &positions {
            page.update_row(*position, |row| row.status = gettext("Waiting"));
        }
        page.is_running.set(true);
        page.stop_requested.set(false);
        page.progress.set_fraction(0.0);
        page.progress.set_visible(true);
        page.update_buttons();

        let page = page.clone();
        glib::spawn_future_local(async move {
            let total = files.len();
            let sources: Vec<&dyn MetadataSource> = if use_musicbrainz {
                vec![&page.musicbrainz]
            } else {
                vec![]
            };
            let summary = tag_files(
                &page.recognizer,
                &sources,
                &files,
                &options,
                |event| page.show_event(event, &positions, &files),
                || page.stop_requested.get(),
            )
            .await;

            // The files that were not reached, when the batch stopped early
            for position in &positions[total - summary.remaining..] {
                page.update_row(*position, |row| row.status = gettext("Not processed"));
            }

            info!("Batch tagging finished: {:?}", summary);
            page.is_running.set(false);
            page.status_label
                .set_text(&summary.describe(options.dry_run));
            page.update_buttons();
        });
    }

    /// Display the progress of the batch that tags FILES, which are the lines
    /// of the list at POSITIONS
    fn show_event(&self, event: BatchEvent, positions: &[u32], files: &[PathBuf]) {
        match event {
            BatchEvent::Started(index) => {
                let position = positions[index];
                self.update_row(position, |row| row.status = gettext("Recognizing..."));
                self.files_view
                    .scroll_to(position, None, gtk::ListScrollFlags::NONE, None);

                let file_name = self.row(position).file_name();
                self.status_label.set_text(&format!(
                    "{}/{} - {}",
                    index + 1,
                    files.len(),
                    file_name
                ));
            }
            BatchEvent::Retrying(_index, reason, pause) => {
                self.status_label.set_text(&format!(
                    "{} {}",
                    reason,
                    gettext("Trying again in %s seconds")
                        .replace("%s", &pause.as_secs().to_string())
                ));
            }
            BatchEvent::Finished(index, outcome) => {
                if let FileOutcome::Failed(reason) = &outcome {
                    error!("Could not tag {}: {}", files[index].display(), reason);
                }
                self.update_row(positions[index], |row| show_outcome(row, outcome));
                self.progress
                    .set_fraction((index + 1) as f64 / files.len() as f64);
            }
        }
    }
}

fn show_outcome(row: &mut FileRow, outcome: FileOutcome) {
    let mut show_song = |tags: &TrackTags| {
        row.song = format!("{} - {}", tags.artist, tags.title);
        row.album = match (&tags.album, &tags.year) {
            (Some(album), Some(year)) => format!("{} ({})", album, year),
            (Some(album), None) => album.clone(),
            (None, Some(year)) => year.clone(),
            (None, None) => String::new(),
        };
    };

    row.is_warning = false;
    row.status_details = String::new();
    match outcome {
        FileOutcome::Tagged(tags, renaming) => {
            show_song(&tags);
            row.status = format!("{} ({})", gettext("Tagged"), tags.source);
            row.is_tagged = true;
            match renaming {
                Renaming::Unchanged => {}
                // The line follows the file, which is the one to tag if the
                // batch is run again
                Renaming::RenamedTo(new_path) => {
                    row.status_details = gettext("Renamed from %s").replace("%s", &row.file_name());
                    row.path = new_path;
                }
                Renaming::Failed(reason) => {
                    row.status = gettext("Tagged, not renamed");
                    row.status_details = reason;
                    row.is_warning = true;
                }
            }
        }
        FileOutcome::Identified(tags) => {
            show_song(&tags);
            row.status = format!("{} ({})", gettext("Recognized"), tags.source);
        }
        FileOutcome::NeedsReview(tags, reason) => {
            show_song(&tags);
            // Short enough to be read in the column, next to the name of
            // the file and to the song
            row.status = gettext("Not the song of the file?");
            row.status_details = format!(
                "{}\n{}",
                reason,
                gettext("Check the box of the file to tag it with this song anyway")
            );
            row.is_warning = true;
            row.is_mismatch = true;
            row.is_selected = false;
        }
        FileOutcome::AlreadyTagged => {
            row.status = gettext("Already tagged");
            row.is_tagged = true;
        }
        FileOutcome::NoMatch => row.status = gettext("No match"),
        FileOutcome::Failed(reason) => row.status = format!("{} {}", gettext("Error:"), reason),
        FileOutcome::Cancelled => row.status = gettext("Not processed"),
    }
}

/// Display, in the cells of COLUMN, the text that TEXT_OF returns for the
/// line of each of them, along with the text of its tooltip and whether the
/// text is a warning
fn show_in_column(column: &gtk::ColumnViewColumn, text_of: fn(&FileRow) -> (String, String, bool)) {
    let factory = gtk::SignalListItemFactory::new();

    factory.connect_setup(|_factory, cell| {
        let cell = cell.downcast_ref::<gtk::ColumnViewCell>().unwrap();
        let label = gtk::Label::new(None);
        label.set_xalign(0.0);
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        label.add_css_class("cell_label");
        cell.set_child(Some(&label));
    });

    factory.connect_bind(move |_factory, cell| {
        let cell = cell.downcast_ref::<gtk::ColumnViewCell>().unwrap();
        let label = cell.child().and_downcast::<gtk::Label>().unwrap();
        let row = cell.item().and_downcast::<glib::BoxedAnyObject>().unwrap();

        let (text, tooltip, is_warning) = text_of(&row.borrow::<FileRow>());
        label.set_text(&text);
        // Cells are reused for other lines, so the color is set both ways
        if is_warning {
            label.add_css_class("warning");
        } else {
            label.remove_css_class("warning");
        }
        label.set_tooltip_text((!tooltip.is_empty()).then_some(tooltip.as_str()));
    });

    column.set_factory(Some(&factory));
}

/// The filters of the dialog that picks files: the audio files whose tags
/// can be written, which is the default, or every file
fn audio_file_filters() -> gio::ListStore {
    let audio_files = gtk::FileFilter::new();
    audio_files.set_name(Some(&gettext("Audio files")));
    for extension in TAGGABLE_EXTENSIONS {
        audio_files.add_suffix(extension);
    }

    let all_files = gtk::FileFilter::new();
    all_files.set_name(Some(&gettext("All files")));
    all_files.add_pattern("*");

    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&audio_files);
    filters.append(&all_files);
    filters
}
