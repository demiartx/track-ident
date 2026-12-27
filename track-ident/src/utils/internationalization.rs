use gettextrs::{LocaleCategory, bind_textdomain_codeset, bindtextdomain, setlocale, textdomain};
use log::warn;
use std::path::{Path, PathBuf};

/// Set up the translation/internationalization part
pub fn setup_internationalization() -> Option<PathBuf> {
    // Paths are kept as `Path`: the directory of track-ident may not be UTF-8
    let translations_path = std::env::current_exe()
        .ok()
        .and_then(|current_exe| find_translations_directory(&current_exe));

    if let Some(ref translations_path) = translations_path
        && let Err(error) = bindtextdomain("track-ident", translations_path.clone())
    {
        warn!("Failed to run bindtextdomain: {:?}", error);
    }

    if let Err(error) = textdomain("track-ident") {
        warn!("Failed to run textdomain: {:?}", error);
    }
    if let Err(error) = bind_textdomain_codeset("track-ident", "UTF-8") {
        warn!("Failed to run bind_textdomain_codeset: {:?}", error);
    }

    unsafe {
        setlocale(LocaleCategory::LcAll, "");
    }

    translations_path
}

/// The first existing translations directory for the binary at CURRENT_EXE
fn find_translations_directory(current_exe: &Path) -> Option<PathBuf> {
    translations_directory_candidates(current_exe)
        .into_iter()
        .find(|path| path.is_dir())
}

/// Where translations are looked for, in order:
/// - "translations" directory next to the binary
/// - "../.." (assuming that the binary is in something
///   like "target/release" or "target/debug" from the root
///   of the source tree)
fn translations_directory_candidates(current_exe: &Path) -> Vec<PathBuf> {
    let Some(binary_dir) = current_exe.parent() else {
        return Vec::new();
    };
    let mut candidates = vec![binary_dir.join("translations").join("locale")];
    if let Some(source_root) = binary_dir.parent().and_then(Path::parent) {
        candidates.push(source_root.join("translations").join("locale"));
    }
    candidates
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_existing_translation_directory_is_used() {
        let root =
            std::env::temp_dir().join(format!("track-ident-translations-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let exe = root.join("target").join("release").join("track-ident.exe");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();

        assert_eq!(find_translations_directory(&exe), None);

        let in_source_tree = root.join("translations").join("locale");
        std::fs::create_dir_all(&in_source_tree).unwrap();
        assert_eq!(find_translations_directory(&exe), Some(in_source_tree));

        let next_to_binary = root
            .join("target")
            .join("release")
            .join("translations")
            .join("locale");
        std::fs::create_dir_all(&next_to_binary).unwrap();
        assert_eq!(find_translations_directory(&exe), Some(next_to_binary));
        std::fs::remove_dir_all(root).unwrap();
    }
}
