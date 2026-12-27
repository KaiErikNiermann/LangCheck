//! Values that change when a file does, for what depends on files beside the document: a
//! checker's own config, a dictionary pack, a word list.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::config::Config;
use crate::packs::PackRegistry;

/// How many files and folders under one folder are looked at. A Vale styles folder with
/// every published style in it has fewer, and a config may name `/`.
const MAX_ENTRIES: usize = 5_000;

/// How much of a Vale config is read for its `StylesPath`, which stands at its top.
const MAX_INI: u64 = 1 << 20;

/// The names Vale looks for, in the folder it runs in and every one above it.
const VALE_CONFIGS: &[&str] = &[".vale.ini", "_vale.ini", "vale.ini"];

/// Size and modification time of the file at `path`, or that there is none.
#[must_use]
pub fn of_file(path: &Path) -> String {
    std::fs::metadata(path).map_or_else(
        |_| "missing".to_string(),
        |meta| {
            let modified = meta
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |since| since.as_nanos());
            format!("{}:{modified}", meta.len())
        },
    )
}

/// The files in `dir`, and in the folders in it when `deep`, each with its stamp.
#[must_use]
pub fn of_folder(dir: &Path, deep: bool) -> Vec<String> {
    let mut stamps = Vec::new();
    let mut folders = vec![dir.to_path_buf()];
    let mut left = MAX_ENTRIES;
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            if left == 0 {
                break;
            }
            left -= 1;
            // Not following a link, which may lead back up.
            let is_folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
            if is_folder && deep {
                folders.push(entry.path());
            } else if !is_folder {
                let path = entry.path();
                stamps.push(format!("{}={}", path.display(), of_file(&path)));
            }
        }
    }
    stamps.sort_unstable();
    stamps
}

/// A value that changes when a file the engines of `config` read does: packs, Vale's config
/// and styles, proselint's config, a provider's script, a plugin.
///
/// Neither the document nor `config` changes with them, so a stored result is only good
/// while this stays the same.
#[must_use]
pub fn of_engine_files(config: &Config) -> u64 {
    let engines = &config.engines;
    let root = config.root.as_deref();
    let vale = engines.vale.enabled.then(|| vale_config(config)).flatten();
    let mut stamps: Vec<String> = Vec::new();
    let mut add = |path: &Path| stamps.push(format!("{}={}", path.display(), of_file(path)));

    if let Some(ini) = &vale {
        add(ini);
    }
    if engines.proselint.enabled
        && let Some(path) = &engines.proselint.config
    {
        add(Path::new(path));
    }
    for provider in &engines.external {
        // A bare command is a program on PATH, which is not looked for here.
        let command = Path::new(&provider.command);
        if command.is_absolute() {
            add(command);
        }
        for arg in &provider.args {
            // `tools/check.py`, or the file in `--rules=rules.txt`.
            let file = arg.split_once('=').map_or(arg.as_str(), |(_, value)| value);
            let file = root.map_or_else(|| PathBuf::from(file), |root| root.join(file));
            if file.is_file() {
                add(&file);
            }
        }
    }
    for plugin in &engines.wasm_plugins {
        add(Path::new(&plugin.path));
    }
    if let Some(styles) = vale.as_deref().and_then(styles_path) {
        stamps.extend(of_folder(&styles, true));
    }
    if engines.hunspell.enabled {
        let packs = PackRegistry::for_hunspell(&engines.hunspell);
        stamps.push(packs.fingerprint(&engines.hunspell.languages).to_string());
    }
    if stamps.is_empty() {
        return 0;
    }
    crate::hashing::stable_hash(&stamps.join("\x1e"))
}

/// A value that changes when the config of the workspace at `root`, a word list or a schema
/// in it does.
#[must_use]
pub fn of_workspace(root: &Path, config: &Config) -> u64 {
    let mut stamps: Vec<String> = Vec::new();
    for name in Config::FILE_NAMES {
        stamps.push(of_file(&root.join(name)));
    }
    let lists = of_folder(&root.join(".languagecheck"), false);
    // The index is in there too, and changes with every check.
    stamps.extend(lists.into_iter().filter(|stamp| stamp.contains(".txt=")));
    stamps.extend(of_folder(&root.join(".langcheck/schemas"), false));
    for path in &config.dictionaries.paths {
        stamps.push(of_file(&root.join(path)));
    }
    if let Some(path) = config.dictionaries.add_to.path() {
        stamps.push(of_file(&root.join(path)));
    }
    // A word with a model word has the forms a Hunspell dictionary gives it.
    let languages = crate::language_words::languages_of(root);
    if !languages.is_empty() {
        let packs = PackRegistry::for_hunspell(&config.engines.hunspell);
        stamps.push(format!("packs={}", packs.fingerprint(&languages)));
    }
    crate::hashing::stable_hash(&stamps.join("\x1e"))
}

/// The config Vale will use: the one named, or the nearest above the workspace.
fn vale_config(config: &Config) -> Option<PathBuf> {
    if let Some(path) = &config.engines.vale.config {
        // A config may name a pipe or a device, which would be waited on.
        return Some(PathBuf::from(path)).filter(|path| path.is_file());
    }
    config
        .root
        .as_deref()?
        .ancestors()
        .flat_map(|folder| VALE_CONFIGS.iter().map(|name| folder.join(name)))
        .find(|path| path.is_file())
}

/// The `StylesPath` of the Vale config at `ini`, which is relative to it.
fn styles_path(ini: &Path) -> Option<PathBuf> {
    let mut text = Vec::new();
    let file = std::fs::File::open(ini).ok()?;
    file.take(MAX_INI).read_to_end(&mut text).ok()?;
    let text = String::from_utf8_lossy(&text);
    let value = text.lines().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        (key.trim() == "StylesPath").then(|| value.trim().to_string())
    })?;
    Some(ini.parent()?.join(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(root: &Path, engines: &str) -> Config {
        Config::parse_text(&format!("engines:\n{engines}"), root, "yaml").unwrap()
    }

    /// Whether writing `file` changes the stamp under `engines`.
    fn notices(engines: &str, before: &[(&str, &str)], file: &str) -> bool {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, text: &str| {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        for (name, text) in before {
            write(name, text);
        }
        let config = config(dir.path(), engines);
        let was = of_engine_files(&config);
        assert_eq!(
            was,
            of_engine_files(&config),
            "the same while nothing changes"
        );
        write(file, "something else entirely");
        was != of_engine_files(&config)
    }

    #[test]
    fn a_checkers_own_files_are_noticed() {
        let vale = "  vale: true\n";
        let ini = (".vale.ini", "StylesPath = styles\n");
        assert!(notices(vale, &[ini], ".vale.ini"));
        assert!(notices(
            vale,
            &[ini, ("styles/House/Very.yml", "")],
            "styles/House/Very.yml"
        ));
        assert!(notices(vale, &[ini], "styles/House/New.yml"));
        let provider =
            "  external: [{name: a, command: python3, args: [tools/check.py, --rules=r.txt]}]\n";
        let files = [("tools/check.py", "v1"), ("r.txt", "")];
        assert!(notices(provider, &files, "tools/check.py"));
        assert!(notices(provider, &files, "r.txt"));
        let plugin = "  wasm_plugins: [{name: a, path: a.wasm}]\n";
        assert!(notices(plugin, &[("a.wasm", "")], "a.wasm"));
    }

    #[test]
    fn a_folder_of_any_size_is_looked_at_in_part() {
        let dir = tempfile::tempdir().unwrap();
        for n in 0..MAX_ENTRIES + 10 {
            std::fs::create_dir(dir.path().join(n.to_string())).unwrap();
            std::fs::write(dir.path().join(format!("{n}/a")), "").unwrap();
        }
        // Every entry looked at was a folder, and none was left for what is in them.
        assert_eq!(of_folder(dir.path(), true), [] as [String; 0]);
    }

    #[cfg(unix)]
    #[test]
    fn a_config_that_is_no_file_is_not_waited_on() {
        let config = config(
            Path::new("/"),
            "  vale: {enabled: true, config: /dev/zero}\n",
        );
        assert_eq!(vale_config(&config), None);
    }

    #[test]
    fn a_pack_put_in_a_search_path_is_noticed() {
        let engines = "  hunspell: {enabled: true, search_paths: [packs]}\n";
        assert!(notices(engines, &[("packs/readme", "")], "packs/de_DE.dic"));
        let engines = "  hunspell: {enabled: true, dictionary_paths: {de: packs}}\n";
        assert!(notices(
            engines,
            &[("packs/de_DE.dic", "")],
            "packs/de_DE.dic"
        ));
        let engines = "  hunspell: {enabled: true, dictionary_paths: {de: packs/de_DE}}\n";
        assert!(notices(
            engines,
            &[("packs/de_DE.dic", "")],
            "packs/de_DE.dic"
        ));
    }

    #[test]
    fn a_pack_a_word_list_waits_for_is_noticed() {
        let dir = tempfile::tempdir().unwrap();
        let config = config(dir.path(), "  hunspell: {search_paths: [packs]}\n");
        std::fs::create_dir(dir.path().join(".languagecheck")).unwrap();
        std::fs::write(dir.path().join(".languagecheck/dictionary.zxx.txt"), "a/b").unwrap();
        let before = of_workspace(dir.path(), &config);
        assert_eq!(before, of_workspace(dir.path(), &config));
        std::fs::create_dir(dir.path().join("packs")).unwrap();
        for file in ["zxx.aff", "zxx.dic"] {
            std::fs::write(dir.path().join("packs").join(file), "").unwrap();
        }
        assert_ne!(before, of_workspace(dir.path(), &config));
    }

    #[test]
    fn files_no_engine_reads_are_not() {
        assert!(!notices("  harper: true\n", &[], ".vale.ini"));
        assert!(!notices("  vale: true\n", &[], "notes.md"));
    }
}
