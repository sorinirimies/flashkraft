//! The settings files of the three front-ends, and what they share.
//!
//! Each front-end keeps its own file in the OS config directory
//! (`…/flashkraft/`): `tui-settings.json`, `gui-settings.json` and
//! `web-settings.json`. They stay separate because the preferences differ
//! (the GUI has a UI scale, theme names are per toolkit), but the **flash
//! history** in them has one shape and is read here as one merged list —
//! [`load_history`] is what every front-end shows.
//!
//! A corrupt or missing file degrades to defaults; writes go through
//! [`write_json_atomic`] so a file is never left half written.

use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::domain::flash_history::{FlashHistoryEntry, MAX_HISTORY_ENTRIES};

/// File written by the Ratatui front-end.
pub const TUI_SETTINGS_FILE: &str = "tui-settings.json";
/// File written by the Iced front-end.
pub const GUI_SETTINGS_FILE: &str = "gui-settings.json";

/// File written by the web dashboard (it only stores history).
pub const WEB_SETTINGS_FILE: &str = "web-settings.json";

/// The subset of a settings file other tools care about.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct SharedSettings {
    /// Theme name as saved by the TUI (the GUI stores an Iced theme name).
    #[serde(default)]
    pub theme: String,
    /// Successful flashes, newest first.
    #[serde(default)]
    pub flash_history: Vec<FlashHistoryEntry>,
}

/// Environment variable that replaces the settings directory (portable
/// installs, tests, running two profiles side by side).
pub const CONFIG_DIR_ENV: &str = "FLASHKRAFT_CONFIG_DIR";

/// The directory all three front-ends keep their settings in:
/// `$FLASHKRAFT_CONFIG_DIR` when set, else `<OS config dir>/flashkraft`.
/// `None` when the OS has no config dir.
pub fn config_dir() -> Option<PathBuf> {
    config_dir_from(std::env::var_os(CONFIG_DIR_ENV), dirs::config_dir())
}

/// [`config_dir`] from its two inputs (pure).
pub fn config_dir_from(
    override_dir: Option<std::ffi::OsString>,
    os_config_dir: Option<PathBuf>,
) -> Option<PathBuf> {
    override_dir
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| os_config_dir.map(|d| d.join("flashkraft")))
}

/// Parse a settings document; anything unparsable yields defaults.
pub fn parse(json: &str) -> SharedSettings {
    serde_json::from_str(json).unwrap_or_default()
}

/// Read one settings file (`None` if absent or unreadable).
pub fn read_file(path: &Path) -> Option<SharedSettings> {
    std::fs::read_to_string(path).ok().map(|s| parse(&s))
}

/// Combine several histories: newest first, exact duplicates removed (the
/// same flash recorded by both front-ends), capped at [`MAX_HISTORY_ENTRIES`].
pub fn merge_history(
    lists: impl IntoIterator<Item = Vec<FlashHistoryEntry>>,
) -> Vec<FlashHistoryEntry> {
    let mut all: Vec<FlashHistoryEntry> = lists.into_iter().flatten().collect();
    all.sort_by_key(|e| std::cmp::Reverse(e.completed_at_unix));
    all.dedup();
    all.truncate(MAX_HISTORY_ENTRIES);
    all
}

/// Merged flash history of both front-ends found in `dir`.
pub fn load_history_from(dir: &Path) -> Vec<FlashHistoryEntry> {
    merge_history(
        [TUI_SETTINGS_FILE, GUI_SETTINGS_FILE, WEB_SETTINGS_FILE]
            .iter()
            .filter_map(|f| read_file(&dir.join(f)))
            .map(|s| s.flash_history),
    )
}

/// Append `entry` to the web dashboard's own history file in `dir`
/// (`web-settings.json`), newest first and capped. Other keys in the file are
/// preserved. Errors are returned so the caller can decide to ignore them —
/// a history write must never fail a flash.
pub fn record_flash_in(dir: &Path, entry: FlashHistoryEntry) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(WEB_SETTINGS_FILE);
    let mut doc: serde_json::Map<String, serde_json::Value> = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let mut history = doc
        .get("flash_history")
        .and_then(|v| serde_json::from_value::<Vec<FlashHistoryEntry>>(v.clone()).ok())
        .unwrap_or_default();
    crate::domain::flash_history::push_entry(&mut history, entry);
    doc.insert(
        "flash_history".into(),
        serde_json::to_value(&history).unwrap_or_default(),
    );
    write_json_atomic(&path, &doc)
}

/// Write `value` as pretty JSON to `path` so that a reader — or a crash —
/// never sees half a file: the text goes to a sibling temp file that is then
/// renamed over the target. The parent directory is created when missing.
pub fn write_json_atomic<T: serde::Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".{}.tmp", std::process::id()));
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, serde_json::to_vec_pretty(value)?)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// [`record_flash_in`] for the real config directory.
pub fn record_flash(entry: FlashHistoryEntry) -> std::io::Result<()> {
    match config_dir() {
        Some(d) => record_flash_in(&d, entry),
        None => Ok(()),
    }
}

/// Merged flash history from the real config directory.
pub fn load_history() -> Vec<FlashHistoryEntry> {
    config_dir()
        .map(|d| load_history_from(&d))
        .unwrap_or_default()
}

/// The TUI's saved theme name found in `dir`, if any.
pub fn saved_theme_name_from(dir: &Path) -> Option<String> {
    read_file(&dir.join(TUI_SETTINGS_FILE))
        .map(|s| s.theme)
        .filter(|t| !t.is_empty())
}

/// The TUI's saved theme name from the real config directory.
pub fn saved_theme_name() -> Option<String> {
    config_dir().and_then(|d| saved_theme_name_from(&d))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, at: u64) -> FlashHistoryEntry {
        FlashHistoryEntry {
            image_path: path.into(),
            drive_label: "Stick — 32 GB".into(),
            size_mb: 700.0,
            completed_at_unix: at,
        }
    }

    #[test]
    fn parse_tolerates_garbage_and_missing_fields() {
        assert!(parse("not json").flash_history.is_empty());
        assert!(parse("{}").theme.is_empty());
        let s = parse(r#"{"theme":"Nord","extra":1}"#);
        assert_eq!(s.theme, "Nord");
    }

    #[test]
    fn merge_sorts_newest_first_dedups_and_caps() {
        let a = vec![entry("a.iso", 10), entry("b.iso", 30)];
        let b = vec![entry("b.iso", 30), entry("c.iso", 20)];
        let m = merge_history([a, b]);
        let order: Vec<_> = m.iter().map(|e| e.image_path.as_str()).collect();
        assert_eq!(order, ["b.iso", "c.iso", "a.iso"]);

        let many = (0..(MAX_HISTORY_ENTRIES as u64 + 5))
            .map(|i| entry(&format!("{i}.iso"), i))
            .collect::<Vec<_>>();
        assert_eq!(merge_history([many]).len(), MAX_HISTORY_ENTRIES);
    }

    #[test]
    fn web_history_is_recorded_merged_and_capped() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..(MAX_HISTORY_ENTRIES as u64 + 3) {
            record_flash_in(dir.path(), entry(&format!("{i}.iso"), 100 + i)).unwrap();
        }
        let h = load_history_from(dir.path());
        assert_eq!(h.len(), MAX_HISTORY_ENTRIES);
        assert_eq!(h[0].image_path, format!("{}.iso", MAX_HISTORY_ENTRIES + 2));
        // unrelated keys survive
        let p = dir.path().join(WEB_SETTINGS_FILE);
        std::fs::write(&p, r#"{"keep":1,"flash_history":[]}"#).unwrap();
        record_flash_in(dir.path(), entry("a.iso", 1)).unwrap();
        assert!(std::fs::read_to_string(p).unwrap().contains("\"keep\""));
    }

    #[test]
    fn loads_both_files_from_a_directory() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(TUI_SETTINGS_FILE),
            r#"{"theme":"Dracula","flash_history":[{"image_path":"t.iso","drive_label":"x","size_mb":1.0,"completed_at_unix":5}]}"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join(GUI_SETTINGS_FILE),
            r#"{"theme":"TokyoNight","flash_history":[{"image_path":"g.iso","drive_label":"x","size_mb":1.0,"completed_at_unix":9}]}"#,
        )
        .unwrap();
        let h = load_history_from(dir.path());
        assert_eq!(h.len(), 2);
        assert_eq!(h[0].image_path, "g.iso");
        assert_eq!(
            saved_theme_name_from(dir.path()).as_deref(),
            Some("Dracula")
        );
    }

    #[test]
    fn empty_directory_yields_nothing() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load_history_from(dir.path()).is_empty());
        assert!(saved_theme_name_from(dir.path()).is_none());
    }

    #[test]
    fn atomic_write_replaces_the_file_and_leaves_no_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested/dir/settings.json");
        write_json_atomic(&path, &serde_json::json!({"a": 1})).unwrap();
        write_json_atomic(&path, &serde_json::json!({"a": 2})).unwrap();
        let back: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(back["a"], 2);
        let names: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(names, ["settings.json"]);
    }

    #[test]
    fn atomic_write_fails_cleanly_when_the_target_is_a_directory() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::create_dir(&path).unwrap();
        assert!(write_json_atomic(&path, &1).is_err());
        assert_eq!(
            std::fs::read_dir(dir.path()).unwrap().count(),
            1,
            "no temp file left"
        );
    }

    #[test]
    fn the_config_dir_can_be_overridden() {
        let os = Some(PathBuf::from("/home/me/.config"));
        assert_eq!(
            config_dir_from(None, os.clone()),
            Some(PathBuf::from("/home/me/.config/flashkraft"))
        );
        assert_eq!(
            config_dir_from(Some("/tmp/profile".into()), os.clone()),
            Some(PathBuf::from("/tmp/profile"))
        );
        assert_eq!(
            config_dir_from(Some("".into()), os),
            Some(PathBuf::from("/home/me/.config/flashkraft")),
            "an empty value is no override"
        );
        assert_eq!(config_dir_from(None, None), None);
    }
}
