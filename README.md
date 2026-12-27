# track-ident

track-ident recognizes songs with Shazam, and tags and renames batches of audio files with what it finds. It is an open-source Shazam client for Windows, written in Rust.

**track-ident is a fork of [SongRec](https://github.com/marin-m/SongRec)**, by Marin Moulinier and its contributors. It does what SongRec does, and adds the tagging of audio files: see [what track-ident adds to SongRec](#what-track-ident-adds-to-songrec).

![Screenshot](packaging/Screenshot_hires_light.png?raw=true)

Features:

* Recognize tracks from an arbitrary audio file.
* Recognize a batch of audio files, and write the title, artist, album, year, genre and cover art of each to its tags, with a preview and a choice of the files to tag. The songs are looked up on MusicBrainz for their track number and album artist, and a song that doesn't match the name of its file is not written without your say. The files can be renamed after their songs, as `Artist - Title`.
* Recognize audio from the microphone.
* Usage from both GUI and command line.
* Provide an history of the recognized songs on the GUI, exportable to CSV.
* Continuous song detection from the microphone, with the ability to choose your input device.
* Ability to recognize songs from your speakers rather than your microphone.

A (command-line only) [Python version](track-ident-python), which the author of SongRec made before rewriting it in Rust for performance, is also available for demonstration purposes. It supports file recognition only.

## What track-ident adds to SongRec

SongRec recognizes one song at a time, from the microphone, the speakers or a file, and shows or prints what it found. track-ident was forked from SongRec 0.8.4 and keeps all of that. What it adds:

* **Tagging a batch of files.** A `tag` command, and a "Tag audio files" page in the window, recognize the files and the folders that they are given, and write the title, artist, album, year, genre and cover art of each song to the tags of its file. MP3, FLAC, M4A, Ogg Vorbis, Opus, WAV, AIFF and other formats are written. SongRec doesn't change any file.
* **A preview, and a choice of the files.** The songs can be listed before anything is written, and each file has a check box in the window: only the checked files are tagged.
* **More complete tags, from MusicBrainz.** Each song that Shazam recognizes is looked up on [MusicBrainz](https://musicbrainz.org/), which adds what Shazam doesn't tell: the album artist, the track number, the number of tracks and the disc number. Covers come from Shazam, in 1200x1200 pixels when available, or from the [Cover Art Archive](https://coverartarchive.org/).
* **A check against wrong matches.** A song is compared with what the file tells itself (its name or, failing that, its tags). When they don't agree, MusicBrainz is searched for the song that the file tells, and if nothing confirms it the file is left untouched and reported as one to check, instead of being tagged with the wrong song.
* **Renaming the files.** The files that are tagged can be renamed `Artist - Title`, without ever replacing a file. The version that the old name told, as in `[Extended Mix]`, is kept in the new name.
* **Ogg Vorbis files are recognized.** In the version that track-ident was forked from, files in this format gave no result, with the `recognize` command as well.

All of this is described in [Tagging a batch of audio files](#tagging-a-batch-of-audio-files).

What differs otherwise from SongRec:

* The program and its command are called `track-ident`, and its application identifier is `io.github.demiartx.track-ident`.
* It keeps its history and its preferences in directories of its own, so it can be installed next to SongRec. The history and the preferences of an installation of SongRec are not taken over.
* It contacts MusicBrainz and the Cover Art Archive when tagging, unless told not to (see [Privacy](#privacy)).
* It is for Windows only. What SongRec has for Linux and macOS was removed: the packages (Flatpak, Snap, Debian, Arch), the Meson build and the man pages, MPRIS, the system tray, running in the background or at login, and the PulseAudio and PipeWire support.
* The texts that track-ident adds are in English only. The rest of the interface uses the translations of SongRec.

## How it works

For useful information about how audio fingerprinting works, you may want to read [this article](http://coding-geek.com/how-shazam-works/) ([archive.org mirror](https://web.archive.org/web/20230215010310/http://coding-geek.com/how-shazam-works/)). To be put simply, Shazam generates a spectrogram (a time/frequency 2D graph of the sound, with amplitude at intersections) of the sound, and maps out the frequency peaks from it (which should match key points of the harmonics of voice or of certains instruments).

Shazam also downsamples the sound at 16 KHz before processing, and cuts the sound in four bands of 250-520 Hz, 520-1450 Hz, 1450-3500 Hz, 3500-5500 Hz (so that if a band is too much scrambled by noise, recognition from other bands may apply). The frequency peaks are then sent to the servers, which subsequently look up the strongest peaks in a database, in order look for the simultaneous presence of neighboring peaks both in the associated reference fingerprints and in the fingerprint we sent.

Hence, the Shazam fingerprinting algorithm, as implemented by the client, is fairly simple, as much of the processing is done server-side. The general functionment of Shazam has been documented in public [research papers](https://www.ee.columbia.edu/~dpwe/papers/Wang03-shazam.pdf) and patents.

## Installation

track-ident runs on Windows 10 and later. It is not published anywhere: build it as described below, which gives a standalone executable and an installer. The `songrec` packages of Linux distributions, Flathub, the Snap Store, Homebrew and crates.io are SongRec, without what track-ident adds.

Both the standalone executable and the installer come with FFMpeg, which is what lets track-ident read other formats than WAV, OGG, FLAC and MP3.

## Compilation

track-ident is built with [MSYS2](https://www.msys2.org/), in its UCRT64 environment. (**WARNING**: Remind to compile the code in "--release" mode for correct performance.)

### Installing Rust and the libraries

In the "MSYS2 UCRT64" shell:

```bash
A="mingw-w64-ucrt-x86_64-"
pacman -Sy ${A}rust ${A}git ${A}blueprint-compiler ${A}upx ${A}7zip unzip \
    grep ${A}sed diffutils ${A}gettext-runtime gettext ${A}gcc ${A}libadwaita \
    ${A}glib2 ${A}gtk4 ${A}pkgconf ${A}dbus ${A}openssl ${A}libsoup3 ${A}nsis \
    ${A}adwaita-icon-theme
```

`rustc` 1.92 or higher and `libadwaita` 1.8 or higher are required.

### Compiling the project

Still in the "MSYS2 UCRT64" shell, this will compile the project and run it:

```bash
git clone https://github.com/demiartx/track-ident
cd track-ident
cp -a .github/hooks/* .git/hooks/
cargo run --release
```

`target/release/track-ident.exe` needs the libraries of MSYS2 to run: start it from the MSYS2 UCRT64 shell, or add `C:\msys64\ucrt64\bin` to the `PATH`. It doesn't need the window to be built: `cargo build --release --no-default-features -F ffmpeg` gives a command line only program.

### Building the packages

```bash
./packaging/windows/build_msys2.sh # dist/windows_release/ and dist/track-ident-standalone.exe
./packaging/windows/build_nsis.sh  # dist/track-ident-installer.exe
```

`dist/windows_release/track-ident.exe` runs on a computer without MSYS2, from the command line as well. See [`packaging/windows`](packaging/windows) for more, including what to do after a change of the interface files.

## Sample usage

Passing no arguments or using the `gui` subcommand will launch the GUI, and try to recognize audio real-time as soon as the application is launched:

```
track-ident
track-ident gui
```

Using the `gui-norecording` subcommand will launch the GUI without recognizing audio as soon as the software is started (you will need to click the "Turn on microphone recognition" button to do so):

```
track-ident gui-norecording
```

The GUI allows you to recognize songs either from your microphone, speakers, or from an audio file. The MP3, FLAC, WAV and OGG formats should be accepted for audio files if FFMpeg is not installed, and any audio or video formats supported by FFMpeg should be accepted if FFMpeg is installed.

The following commands allow to recognize sound from your microphone or from a file using the command line (`listen` runs while the microphone is usable while `recognize` recognizes only one song), use the `-h` flag in order to see all the available options:

```
track-ident listen -h
track-ident recognize -h
```

By default, only the artist and track name of the concerned song are displayed to the standard output, and other information may be displayed to the error output. The `--csv` and `--json` options allow to display more programmatically usable information to the standard output.

### Tagging a batch of audio files

track-ident can recognize a batch of audio files, and write the title, artist, album, release year, genre and cover art of the song of each file to its tags. It can rename the files after their songs as well, as `Artist - Title.mp3`. This is available both from the command line and from the GUI.

Each file goes through these steps:

1. Shazam recognizes the song from the audio of the file.
2. The song is checked against what the file tells itself: its name or, when its name tells nothing (`track01.flac`), the title of its tags. `Night Walker (Linne Theme)` is not what a file called `Funk Star [Extended Mix] [2294576225].flac` is expected to be. A file whose name holds the title among other things (`01 - Artist - Title (Radio Edit).mp3`) passes this check, and so does a file whose name and tags tell nothing. The name counts before the tags because the tags may be those of an earlier, wrong, recognition.
3. A song that passes the check is looked up on [MusicBrainz](https://musicbrainz.org/), by the identifier of its recording (ISRC) when Shazam gives one, or else by its title and artist. When MusicBrainz knows it, its title, artist, album, album artist, track number, number of tracks, disc number and year are the ones written, which are more complete and more consistent than those of Shazam. Otherwise, or when MusicBrainz can't be reached, what Shazam knows is written.
4. For a song that fails the check, MusicBrainz is searched for the song that the name or the tags of the file tell instead. It is used when a recording of that title and of the same duration as the file is found, without a doubt about which one. Otherwise **the file is left as it is and reported as one to check**: nothing is written to it unless you ask for it (see below). The same search is done for a file that Shazam doesn't know at all.

What is written, in both cases:

* The tags that neither Shazam nor MusicBrainz know, such as the lyrics, are kept as they are.
* The cover art is embedded as the front cover, and replaces the cover that the file had. The other pictures of the file are kept. It is the cover of Shazam, in 1200x1200 pixels when available, when the album is the one that Shazam tells, or else the cover that the [Cover Art Archive](https://coverartarchive.org/) has for the album of MusicBrainz.
* The genre is the one of Shazam when it tells one.
* The files are modified in place: you may want to run a preview, or to try on a copy of a few files, first.
* The tags of MP3, FLAC, M4A, Ogg Vorbis, Opus, WAV, AIFF, AAC, APE, WavPack, Musepack and Speex files can be written. FFMpeg is needed to recognize some of these formats (see above).
* A file that can't be read, or whose song Shazam doesn't know, is reported and left as it is, and the batch goes on with the next file.
* When Shazam limits the rate of the requests, or can't be reached, track-ident waits and asks again. After four failed attempts for the same file, the batch stops and the remaining files are reported as not processed.
* MusicBrainz often answers that it is busy: the request is then sent again, up to ten times. A file is never failed because MusicBrainz can't be reached: it gets what Shazam knows, or is reported as one to check.

When asked to, track-ident also renames each file that it tags, as `Artist - Title`:

* The file stays in its directory and keeps its extension: `track01.flac` becomes `Daft Punk - Around the World.flac`.
* The name is made of the artist and the title that were written to the tags. With the option that keeps the existing tags, these are the ones that the file had.
* The version that the file told is kept in its name when the title of the song doesn't tell it: `Funk Star [Extended Mix] [2294576225].flac`, recognized as `Funk Star` by `Someone`, becomes `Someone - Funk Star (Extended Mix).flac`. A version is a part in parentheses or brackets of the old name of the file, or of the title that its tags had, that holds a word such as `extended`, `mix`, `remix`, `edit`, `version`, `live`, `remaster`, `instrumental`, `acoustic` or `demo`, or the end of a name like `Artist - Title - Extended Mix`. It is written as it was, in parentheses. Other parts, such as `(Official Video)`, are dropped. The title in the tags is not changed, and nothing is carried over from a file whose name told another song.
* The characters that a file name can't have on Windows (`< > : / \ | ? *`) are replaced by `_`, and `"` by `'`, on every system: `AC/DC - Who Made Who?` gives `AC_DC - Who Made Who_.mp3`. A very long name is cut.
* No file is ever replaced. When another file has the name already, a number is added: `Artist - Title (2).mp3`.
* Only the files that are tagged are renamed: a preview renames nothing, and neither a file to check, a file that is not recognized nor a file that is skipped is renamed.
* A file that is tagged but can't be renamed, for example because another program is using it, keeps its name and is reported.

#### From the command line

The `tag` subcommand takes files and directories. Directories are searched for audio files, at any depth:

```
track-ident tag C:\Music\untagged song.mp3
```

The song found for each file is printed to the standard output, as `path: Artist - Title (Album, Year)`, and the progress, the files to check and the files that could not be tagged are reported to the error output. The exit status is 0 only when every file got its tags, and its new name when the files are renamed. These options are available (see `track-ident tag -h`):

* `-n`, `--dry-run`: print the song recognized for each file without changing any file. Use it first to check what would be written.
* `-k`, `--keep-existing`: only write the tags that a file doesn't have yet, instead of replacing them.
* `-s`, `--skip-tagged`: leave out the files that have a title and an artist already, without asking Shazam about them. This is useful to resume a batch that was interrupted.
* `--no-cover`: don't embed the cover art.
* `-r`, `--rename`: rename each file that is tagged after its song, as `Artist - Title`, without replacing any file (see above). The new path is the one that is printed to the standard output.
* `--no-musicbrainz`: don't look the songs up on MusicBrainz, and only write what Shazam knows about them. The songs are still checked against the names and the tags of the files.
* `--accept-mismatch`: write the song that Shazam found even when the name or the tags of the file tell another song, instead of leaving the file as it is. Use it on the files that were reported as ones to check, once you have checked that their song is the right one.
* `-i`, `--request-interval`: the time between two requests to Shazam, in seconds (10 by default). Increase it if you are rate-limited.

For example, to check what a folder would be tagged with, then to tag only the files that have no title and artist yet:

```
track-ident tag --dry-run C:\Music\untagged
track-ident tag --skip-tagged C:\Music\untagged
```

And to tag the files of a folder and name them after their songs:

```
track-ident tag --rename C:\Music\untagged
```

A file to check is reported like this, and is not printed to the standard output:

```
Funk Star [Extended Mix] [2294576225].flac: The song found doesn't match "Funk Star [Extended Mix]" (Raito - Night Walker (Linne Theme)). File left as it is: check it, then pass --accept-mismatch to tag it with this song
```

#### From the GUI

Open "Tag audio files" on the main window, then:

1. Use "Add files..." or "Add a folder..." to fill the list. The audio files of a folder, and of its subfolders, are all added.
2. Optionally turn "Preview only" on and press "Start preview": each file is recognized, and its song and album are listed, without any file being changed. The "Status" column tells where the information of each song comes from (`Recognized (MusicBrainz)` or `Recognized (Shazam)`).
3. Each file has a check box, checked by default. Only the checked files are recognized and tagged: uncheck the files whose song is wrong, or that you want to leave as they are. The button next to "Add a folder..." checks all the files, or none of them.
4. A file whose song doesn't match its name or its tags is unchecked for you, and its status is "Not the song of the file?", in orange: the song that was found is listed for you to look at, and nothing is written to the file. If the song is the right one after all, check the box of the file again: it is tagged with that song the next time you press the button. The button that checks all the files leaves these ones unchecked.
5. Optionally turn "Rename the files" on, for each file that is tagged to be named `Artist - Title`. The list then shows the new name of each file, and the tooltip of its status tells the name that it had.
6. Turn "Preview only" off and press "Start tagging". The files that were recognized during the preview are not asked to Shazam or to MusicBrainz again.

The "Keep existing tags", "Skip tagged files", "Embed cover art", "Look the songs up on MusicBrainz" and "Rename the files" switches do the same as the `--keep-existing`, `--skip-tagged`, `--no-cover`, `--no-musicbrainz` and `--rename` options of the command line. The time between two requests is the "Shazam interval between requests" setting of the preferences of track-ident. A batch that is running can be stopped with the "Stop" button, and the files that are tagged already are left out when it is started again.

The above decribes the newer CLI interface of track-ident, but an older interface, operating only on audio files or raw audio fingerprints, is also available and described below.

The following subcommand will try to recognize audio from the middle of an audio file, and print the JSON response from Shazam servers:

```
track-ident audio-file-to-recognized-song sound_file.mp3
```

The following subcommands will do the same with an intermediary step, manipulating data-URI audio fingerprints as used by Shazam internally:

```
track-ident audio-file-to-fingerprint sound_file.mp3
track-ident fingerprint-to-recognized-song 'data:audio/vnd.shazam.sig;base64,...'
```

When using the application, you may notice that certain information will be saved to `%APPDATA%\track-ident`, including the CSV-format list of the last recognized songs and the last selected microphone input device (so that it is chosen back when restarting the app). You may want to delete this directory in case of persistent issues.

## Privacy

track-ident collects no data. It contacts no other servers than Shazam's, except when tagging a batch of audio files with the lookup on MusicBrainz turned on, which is the default (see below). track-ident does not upload raw audio data anywhere: only fingerprints of the audio are uploaded, which means sequences of frequency peaks encoded in the form of "(frequency, amplitude, time)" tuples.

This does not suffice to represent anything hearable alone; that means that no actually hearable sound (e.g voice fragments) is sent to servers, only metadata derived on the characteristics of the sound that may only suffice to recognize a song already known by Shazam is being sent.

When tagging a batch of audio files, the songs are searched on [MusicBrainz](https://musicbrainz.org/), and covers may be downloaded from the [Cover Art Archive](https://coverartarchive.org/). What is sent to MusicBrainz is the recording identifier (ISRC), the title and the artist of the song that Shazam found, or, for a file whose song doesn't match its name or that Shazam doesn't know, the title and the artist that the tags or the name of the file tell. No audio, fingerprint or file path is sent. The requests are identified as coming from this application (`track-ident`), as MusicBrainz requires, and at most one is sent per second. The `--no-musicbrainz` option, or the "Look the songs up on MusicBrainz" switch of the GUI, turns all of this off.

## Contributing

Please follow the [GNOME Code of conduct](https://conduct.gnome.org/) when interacting within the boundaries of the project.

Generative AI-based tools may be tolerated (while keeping [highly discouraged for various reasons](https://eugenrochko.com/robots)) in assisting producing code, but:
* Keep in mind that frontier models are produced by ethically bad companies, harm the planet and degrade trust
* Don't use these instead of your brain
* In order to ensure quality, always review *all* their output
* Ensure meaningful comments, variable names, function names
* Even though they may be useful in fixing edge cases and producing unit tests, avoid totally needless tests
* Please explictly specify that you used these when submitting a pull request
* Don't use the `Co-Authored-By:` headers in commits, LLMs are not humans

## Legal

This software is released under the [GNU GPL v3](https://www.gnu.org/licenses/gpl-3.0.html) license. It is a fork of [SongRec](https://github.com/marin-m/SongRec), which is the work of Marin Moulinier and of its contributors, and which is under the same license. It was created with the intent of providing interoperability between the remote Shazam services and Linux-based deskop systems.

Please note that in certain countries located outside of the European Union, especially the United States, software patents may apply.

