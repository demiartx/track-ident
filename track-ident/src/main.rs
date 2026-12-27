#![cfg_attr(feature = "gui", windows_subsystem = "windows")]

pub mod cli_main;
pub mod cli_tag;

mod core {
    pub mod batch_tagging;
    pub mod http_task;
    pub mod logging;
    pub mod metadata_sources;
    pub mod microphone_thread;
    pub mod musicbrainz;
    pub mod preferences;
    pub mod processing_thread;
    pub mod thread_messages;

    mod audio_controllers {
        pub mod audio_backend;
        pub mod cpal;
    }

    pub mod fingerprinting {
        pub mod algorithm;
        pub mod communication;
        mod hanning;
        pub mod signature_format;
        mod user_agent;
    }
}

#[cfg(feature = "gui")]
mod gui {
    pub mod batch_tagging_page;
    pub mod main_window;
    pub mod song_history_interface;

    pub mod context_menu;
    pub mod history_entry;
    pub mod listed_device;
}

mod utils {
    pub mod csv_song_history;
    pub mod file_renaming;
    pub mod filesystem_operations;
    pub mod internationalization;
    pub mod tag_writer;
    pub mod track_matching;
}

mod plugins {
    #[cfg(feature = "ffmpeg")]
    pub mod ffmpeg_wrapper;
}

use crate::core::fingerprinting::algorithm::SignatureGenerator;
use crate::core::fingerprinting::communication::recognize_song_from_signature;
use crate::core::fingerprinting::signature_format::DecodedSignature;

use crate::cli_main::{CLIOutputType, CLIParameters, cli_main};
use crate::cli_tag::{TagParameters, tag_main};
use crate::core::batch_tagging::BatchOptions;
use crate::core::logging::Logging;
#[cfg(feature = "gui")]
use crate::gui::main_window::gui_main;
use crate::utils::filesystem_operations::AudioInput;
use crate::utils::internationalization::setup_internationalization;

use clap::{Arg, ArgAction, Command, command};
use gettextrs::gettext;
use log::{debug, error};
use soup::prelude::SessionExt;
use std::error::Error;

macro_rules! base_app {
    () => {
        command!()
        .about(gettext("An open-source Shazam client for Windows, written in Rust."))
        .author("Marin M. - Fossplant.re")
        /* .help_template("\
track-ident {version}
{about-with-newline}
{usage-heading} {usage}

{all-args}{after-help}
") */

                // Cf. https://docs.rs/clap/latest/clap/_derive/_tutorial/index.html
                    // ^ rewrite using this new syntax
                // Cf. https://docs.rs/clap/latest/clap/_tutorial/index.html
                // Cf. https://docs.rs/clap/latest/clap/
                // Cf. https://github.com/clap-rs/clap/tree/master/examples
        .arg(
            Arg::new("verbose")
                .short('v')
                .long("verbose")
                .action(ArgAction::Count)
                .help(gettext("-v: Set the log level to DEBUG instead of INFO for track-ident-related messages\n\
-vv: Set the log level to DEBUG for track-ident-related messages and INFO for library-related messages\n\
-vvv: Set the log level to TRACE"))
        )
        .subcommand(
            Command::new("listen")
                .about(gettext("Run as a command-line program listening the microphone and printing recognized songs to stdout"))
                .arg(
                    Arg::new("list-devices")
                        .short('l')
                        .long("list-devices")
                        .action(ArgAction::SetTrue)
                        .help(gettext("List available audio devices and quit"))
                )
                .arg(
                    Arg::new("audio-device")
                        .short('d')
                        .long("audio-device")
                        .help(gettext("Specify the audio device to use"))
                )
                .arg(
                    Arg::new("request-interval")
                        .short('i')
                        .long("request-interval")
                        .default_value("10")
                        .value_parser(clap::value_parser!(u64).range(1..))
                        .help(gettext("Shazam interval between requests in seconds (increase if you are rate-limited)"))
                )
                .arg(
                    Arg::new("json")
                        .short('j')
                        .long("json")
                        .conflicts_with("csv")
                        .action(ArgAction::SetTrue)
                        .help(gettext("Enable printing full song info in JSON"))
                )
                .arg(
                    Arg::new("csv")
                        .short('c')
                        .long("csv")
                        .action(ArgAction::SetTrue)
                        .help(gettext("Enable printing full song info in the CSV format"))
                )
        )
        .subcommand(
            Command::new("recognize")
                .about(gettext("Recognize one song from a sound file or microphone and print its info."))
                .arg(
                    Arg::new("list-devices")
                        .short('l')
                        .long("list-devices")
                        .action(ArgAction::SetTrue)
                        .help(gettext("List available audio devices and quit"))
                )
                .arg(
                    Arg::new("audio-device")
                        .short('d')
                        .long("audio-device")
                        .action(ArgAction::Set)
                        .help(gettext("Specify the audio device to use"))
                )
                .arg(
                    Arg::new("request-interval")
                        .short('i')
                        .long("request-interval")
                        .default_value("10")
                        .value_parser(clap::value_parser!(u64).range(1..))
                        .help(gettext("Shazam interval between requests in seconds (increase if you are rate-limited)"))
                )
                .arg(
                    Arg::new("json")
                        .short('j')
                        .long("json")
                        .conflicts_with("csv")
                        .action(ArgAction::SetTrue)
                        .help(gettext("Enable printing full song info in JSON"))
                )
                .arg(
                    Arg::new("csv")
                        .short('c')
                        .long("csv")
                        .action(ArgAction::SetTrue)
                        .help(gettext("Enable printing full song info in the CSV format"))
                )
                .arg(
                    Arg::new("input_file")
                        .value_parser(clap::value_parser!(std::path::PathBuf))
                        .required(false)
                        .help(gettext("Recognize a file instead of using mic input"))
                )
        )
        .subcommand(
            Command::new("tag")
                .about(gettext("Recognize each of the given audio files, and write the title, artist, album, year, genre and cover art of its song to its tags. The songs are looked up on MusicBrainz for what Shazam doesn't know about them."))
                .arg(
                    Arg::new("dry-run")
                        .short('n')
                        .long("dry-run")
                        .action(ArgAction::SetTrue)
                        .help(gettext("Print the song recognized for each file without changing any file"))
                )
                .arg(
                    Arg::new("keep-existing")
                        .short('k')
                        .long("keep-existing")
                        .action(ArgAction::SetTrue)
                        .help(gettext("Only write the tags that a file doesn't have yet, instead of replacing them"))
                )
                .arg(
                    Arg::new("skip-tagged")
                        .short('s')
                        .long("skip-tagged")
                        .action(ArgAction::SetTrue)
                        .help(gettext("Leave out the files that have a title and an artist already"))
                )
                .arg(
                    Arg::new("no-cover")
                        .long("no-cover")
                        .action(ArgAction::SetTrue)
                        .help(gettext("Don't embed the cover art"))
                )
                .arg(
                    Arg::new("rename")
                        .short('r')
                        .long("rename")
                        .action(ArgAction::SetTrue)
                        .help(gettext("Rename each file that is tagged after its song, as \"Artist - Title\", without replacing any file"))
                )
                .arg(
                    Arg::new("no-musicbrainz")
                        .long("no-musicbrainz")
                        .action(ArgAction::SetTrue)
                        .help(gettext("Don't look the songs up on MusicBrainz: only write what Shazam knows about them"))
                )
                .arg(
                    Arg::new("accept-mismatch")
                        .long("accept-mismatch")
                        .action(ArgAction::SetTrue)
                        .help(gettext("Write the song that Shazam found even when the name or the tags of the file tell another song, instead of leaving the file as it is"))
                )
                .arg(
                    Arg::new("request-interval")
                        .short('i')
                        .long("request-interval")
                        .default_value("10")
                        .value_parser(clap::value_parser!(u64).range(1..))
                        .help(gettext("Shazam interval between requests in seconds (increase if you are rate-limited)"))
                )
                .arg(
                    Arg::new("input_files")
                        .value_parser(clap::value_parser!(std::path::PathBuf))
                        .required(true)
                        .num_args(1..)
                        .help(gettext("The audio files to tag. The audio files of a directory, and of its subdirectories, are all tagged."))
                )
        )
        .subcommand(
            Command::new("audio-file-to-recognized-song")
                .about(gettext("Generate a Shazam fingerprint from a sound file, perform song recognition towards Shazam's servers and print obtained information to the standard output."))
                .arg(
                    Arg::new("input_file")
                        .value_parser(clap::value_parser!(std::path::PathBuf))
                        .required(true)
                        .help(gettext("The audio file to recognize."))
                )
        )
        .subcommand(
            Command::new("microphone-to-recognized-song")
                .about(gettext("Recognize a currently playing song using the microphone and print obtained information to the standard output"))
                .arg(
                    Arg::new("list-devices")
                        .short('l')
                        .long("list-devices")
                        .action(ArgAction::SetTrue)
                        .help(gettext("List available audio devices and quit"))
                )
                .arg(
                    Arg::new("audio-device")
                        .short('d')
                        .long("audio-device")
                        .help(gettext("Specify the audio device to use"))
                )
                .arg(
                    Arg::new("request-interval")
                        .short('i')
                        .long("request-interval")
                        .default_value("10")
                        .value_parser(clap::value_parser!(u64).range(1..))
                        .help(gettext("Shazam interval between requests in seconds (increase if you are rate-limited)"))
                )
        )
        .subcommand(
            Command::new("audio-file-to-fingerprint")
                .about(gettext("Generate a Shazam fingerprint from a sound file, and print it to the standard output."))
                .arg(
                    Arg::new("input_file")
                        .value_parser(clap::value_parser!(std::path::PathBuf))
                        .required(true)
                        .help(gettext("The .WAV or .MP3 file to generate an audio fingerprint for."))
                )
        )
        .subcommand(
            Command::new("fingerprint-to-recognized-song")
                .about(gettext("Take a data-URI Shazam fingerprint, perform song recognition towards Shazam's servers and print obtained information to the standard output."))
                .arg(
                    Arg::new("fingerprint")
                        .required(true)
                        .help(gettext("The data-URI Shazam fingerprint to recognize."))
                )
        )
    };
}

#[cfg(feature = "gui")]
macro_rules! gui_app {
    () => {
        base_app!()
        .subcommand(
            Command::new("gui")
                .about(gettext("The default action. Display a GUI."))
                .arg(
                    Arg::new("input_file")
                        .value_parser(clap::value_parser!(std::path::PathBuf))
                        .required(false)
                        .help(gettext("An optional audio file to recognize on the launch of the application."))
                )
        )
        .subcommand(
            Command::new("gui-norecording")
                .about(gettext("Launch the GUI, but don't recognize audio through the microphone as soon as it is launched (rather than expecting the user to click on a button)."))
                .arg(
                    Arg::new("input_file")
                        .value_parser(clap::value_parser!(std::path::PathBuf))
                        .required(false)
                        .help(gettext("An optional audio file to recognize on the launch of the application."))
                )
        )
    };
}

#[cfg(feature = "gui")]
macro_rules! app {
    () => {
        gui_app!()
    };
}

#[cfg(not(feature = "gui"))]
macro_rules! app {
    () => {
        base_app!()
    };
}

/// Ask Shazam to recognize a signature and print its response. Errors are
/// returned instead of unwrapped inside a future spawned on a GLib main
/// loop, where a panic would leave the loop, and the program, running forever.
fn print_recognized_song(signature: &DecodedSignature) -> Result<(), Box<dyn Error>> {
    let session = soup::Session::new();
    session.set_timeout(20);

    let response = glib::MainContext::default()
        .block_on(recognize_song_from_signature(&session, signature))?;
    println!("{}", serde_json::to_string_pretty(&response)?);
    Ok(())
}

/// Exit with a failure status, that scripts can check, when the command line
/// interface stopped on an error
fn exit_on_failure(succeeded: bool) {
    if !succeeded {
        std::process::exit(1);
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    // Set up the translation/internationalization part

    let i18n_folder = setup_internationalization();

    // TODO simplify the code in this module etc. path handling ^

    // Collect the program arguments

    let args = app!().get_matches();

    // Set up logging

    let log_object: Logging = match args.get_count("verbose") {
        0 => Logging::setup_logging(log::LevelFilter::Warn, log::LevelFilter::Info),
        1 => Logging::setup_logging(log::LevelFilter::Warn, log::LevelFilter::Debug),
        2 => Logging::setup_logging(log::LevelFilter::Info, log::LevelFilter::Debug),
        _ => Logging::setup_logging(log::LevelFilter::Trace, log::LevelFilter::Trace),
    };

    Logging::bind_glib_logging();

    match i18n_folder {
        Some(path) => {
            debug!("Translations folder found at: {}", path.display());
        }
        None => {
            debug!("Translations folder set to system default");
        }
    };

    // Set the application ID of the program.

    glib::set_prgname(Some("io.github.demiartx.track-ident"));

    // Parse other arguments

    match args.subcommand_name() {
        Some("audio-file-to-recognized-song") => {
            let subcommand_args = args
                .subcommand_matches("audio-file-to-recognized-song")
                .unwrap();

            let input = AudioInput::new(
                subcommand_args
                    .get_one::<std::path::PathBuf>("input_file")
                    .unwrap(),
            )?;

            print_recognized_song(&SignatureGenerator::make_signature_from_file(input.path())?)?;
        }
        Some("audio-file-to-fingerprint") => {
            let subcommand_args = args
                .subcommand_matches("audio-file-to-fingerprint")
                .unwrap();

            let input = AudioInput::new(
                subcommand_args
                    .get_one::<std::path::PathBuf>("input_file")
                    .unwrap(),
            )?;

            println!(
                "{}",
                SignatureGenerator::make_signature_from_file(input.path())?.encode_to_uri()?
            );
        }
        Some("fingerprint-to-recognized-song") => {
            let subcommand_args = args
                .subcommand_matches("fingerprint-to-recognized-song")
                .unwrap();

            let fingerprint_string = subcommand_args.get_one::<String>("fingerprint").unwrap();

            match DecodedSignature::decode_from_uri(fingerprint_string) {
                Ok(signature) => print_recognized_song(&signature)?,
                Err(error) => {
                    error!("{} {}", gettext("Error decoding fingerprint:"), error);
                    std::process::exit(1);
                }
            };
        }
        Some("listen") => {
            let subcommand_args = args.subcommand_matches("listen").unwrap();
            let list_devices = subcommand_args.get_flag("list-devices");
            let audio_device = subcommand_args.get_one::<String>("audio-device").cloned();
            let request_interval = *subcommand_args.get_one::<u64>("request-interval").unwrap();
            let enable_json = subcommand_args.get_flag("json");
            let enable_csv = subcommand_args.get_flag("csv");

            exit_on_failure(cli_main(CLIParameters {
                list_devices,
                recognize_once: false,
                audio_device,
                request_interval,
                input_file: None,
                output_type: if enable_json {
                    CLIOutputType::JSON
                } else if enable_csv {
                    CLIOutputType::CSV
                } else {
                    CLIOutputType::SongName
                },
            })?);
        }
        Some("recognize") => {
            let subcommand_args = args.subcommand_matches("recognize").unwrap();
            let list_devices = subcommand_args.get_flag("list-devices");
            let audio_device = subcommand_args.get_one::<String>("audio-device").cloned();
            let request_interval = *subcommand_args.get_one::<u64>("request-interval").unwrap();
            let input_file = subcommand_args.get_one::<std::path::PathBuf>("input_file");
            // Kept until `cli_main` returns, as it deletes the copy of the
            // standard input. `--list-devices` doesn't read the input.
            let input = match input_file {
                Some(input_file) if !list_devices => Some(AudioInput::new(input_file)?),
                _ => None,
            };
            let input_file = match &input {
                Some(input) => Some(input.path().to_path_buf()),
                None => input_file.cloned(),
            };
            let enable_json = subcommand_args.get_flag("json");
            let enable_csv = subcommand_args.get_flag("csv");

            let succeeded = cli_main(CLIParameters {
                list_devices,
                recognize_once: true,
                audio_device,
                request_interval,
                input_file,

                output_type: if enable_json {
                    CLIOutputType::JSON
                } else if enable_csv {
                    CLIOutputType::CSV
                } else {
                    CLIOutputType::SongName
                },
            })?;
            // `exit` skips destructors
            drop(input);
            exit_on_failure(succeeded);
        }
        Some("tag") => {
            let subcommand_args = args.subcommand_matches("tag").unwrap();
            let request_interval = *subcommand_args.get_one::<u64>("request-interval").unwrap();

            let mut options =
                BatchOptions::with_interval(std::time::Duration::from_secs(request_interval));
            options.dry_run = subcommand_args.get_flag("dry-run");
            options.keep_existing = subcommand_args.get_flag("keep-existing");
            options.skip_tagged = subcommand_args.get_flag("skip-tagged");
            options.embed_cover = !subcommand_args.get_flag("no-cover");
            options.accept_mismatch = subcommand_args.get_flag("accept-mismatch");
            options.rename = subcommand_args.get_flag("rename");

            exit_on_failure(tag_main(TagParameters {
                use_musicbrainz: !subcommand_args.get_flag("no-musicbrainz"),
                inputs: subcommand_args
                    .get_many::<std::path::PathBuf>("input_files")
                    .unwrap()
                    .cloned()
                    .collect(),
                options,
            }));
        }
        Some("microphone-to-recognized-song") => {
            let subcommand_args = args
                .subcommand_matches("microphone-to-recognized-song")
                .unwrap();
            let list_devices = subcommand_args.get_flag("list-devices");
            let audio_device = subcommand_args.get_one::<String>("audio-device").cloned();
            let request_interval = *subcommand_args.get_one::<u64>("request-interval").unwrap();

            exit_on_failure(cli_main(CLIParameters {
                list_devices,
                recognize_once: true,
                audio_device,
                request_interval,
                input_file: None,
                output_type: CLIOutputType::JSON,
            })?);
        }
        #[cfg(feature = "gui")]
        Some("gui-norecording") => {
            let subcommand_args = args.subcommand_matches("gui-norecording").unwrap();

            gui_main(
                log_object,
                false,
                subcommand_args
                    .get_one::<std::path::PathBuf>("input_file")
                    .cloned(),
            )?;
        }
        #[cfg(feature = "gui")]
        Some("gui") | None => {
            if let Some(subcommand_args) = args.subcommand_matches("gui") {
                gui_main(
                    log_object,
                    true,
                    subcommand_args
                        .get_one::<std::path::PathBuf>("input_file")
                        .cloned(),
                )?;
            } else {
                gui_main(log_object, true, None)?;
            }
        }
        #[cfg(not(feature = "gui"))]
        None => {
            exit_on_failure(cli_main(CLIParameters {
                list_devices: false,
                recognize_once: false,
                audio_device: None,
                request_interval: 10,
                input_file: None,
                output_type: CLIOutputType::SongName,
            })?);
        }
        _ => unreachable!(),
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request_interval(subcommand: &str, value: &str) -> Result<u64, clap::Error> {
        let args = app!().try_get_matches_from(["track-ident", subcommand, "-i", value])?;
        Ok(*args
            .subcommand_matches(subcommand)
            .unwrap()
            .get_one::<u64>("request-interval")
            .unwrap())
    }

    #[test]
    fn request_interval_must_be_at_least_one_second() {
        for subcommand in ["listen", "recognize", "microphone-to-recognized-song"] {
            assert_eq!(request_interval(subcommand, "1").unwrap(), 1);
            assert_eq!(request_interval(subcommand, "30").unwrap(), 30);
            let error = request_interval(subcommand, "0").unwrap_err();
            assert_eq!(error.kind(), clap::error::ErrorKind::ValueValidation);
        }
    }
}
