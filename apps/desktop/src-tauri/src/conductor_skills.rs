//! Conductor skills: the two native operations the skills library needs.
//!
//! * `conductor_skills_read_folder`: read a skill folder the person picked.
//!   Read-only, text files only, no symlinks, size-capped. Verification
//!   (manifest, checksums, dry-run) happens in the app before anything is kept.
//! * `conductor_skills_export`: copy a skill into another agent's folder
//!   (Claude Code, the shared ~/.agents folder, Hermes, or a project's Cursor
//!   rules). Refused unless the person confirmed on a card (`confirmed`), the
//!   name and every relative path are safe, and the destination is one of the
//!   fixed folders. An existing copy is moved to a timestamped backup first.
//!
//! Nothing here runs a script, follows a link out of the folder, or sends data
//! anywhere.
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};

const MAX_FILES: usize = 64;
const MAX_FILE: u64 = 256 * 1024;
const MAX_TOTAL: u64 = 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SkillFile {
    pub path: String,
    pub content: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderRead {
    pub folder_name: String,
    pub files: Vec<SkillFile>,
}

#[derive(Debug, Serialize)]
pub struct Exported {
    pub dir: String,
    pub backup: Option<String>,
}

pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.split('-').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()))
}

pub fn safe_rel(path: &str) -> bool {
    if path.is_empty() || path.len() > 200 || path.contains('\\') || path.contains('\0') {
        return false;
    }
    let p = Path::new(path);
    p.components().all(|c| matches!(c, Component::Normal(s) if !s.to_string_lossy().starts_with('.')))
}

fn home() -> Result<PathBuf, String> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .ok_or_else(|| "Your home folder could not be found.".to_string())
}

/// The fixed destination folder for a target. `project` is only used for Cursor rules.
pub fn target_dir(home: &Path, target: &str, name: &str, project: Option<&str>) -> Result<PathBuf, String> {
    match target {
        "claude-code" => Ok(home.join(".claude").join("skills").join(name)),
        "agents" => Ok(home.join(".agents").join("skills").join(name)),
        "hermes" => Ok(home.join(".hermes").join("skills").join(name)),
        "cursor-rule" => {
            let p = PathBuf::from(project.ok_or("Choose a project for a Cursor rule.")?);
            if !p.is_absolute() || !p.is_dir() {
                return Err("Choose an existing project folder.".into());
            }
            Ok(p.join(".cursor").join("rules"))
        }
        _ => Err("Unknown destination.".into()),
    }
}

pub fn read_folder(root: &Path) -> Result<FolderRead, String> {
    let meta = std::fs::symlink_metadata(root).map_err(|_| "That folder could not be opened.".to_string())?;
    if !meta.is_dir() {
        return Err("Choose a folder.".into());
    }
    let mut files = Vec::new();
    let mut total = 0u64;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let mut entries: Vec<_> = std::fs::read_dir(&dir).map_err(|_| "A folder could not be read.".to_string())?.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let md = std::fs::symlink_metadata(e.path()).map_err(|_| "A file could not be read.".to_string())?;
            if md.file_type().is_symlink() {
                return Err(format!("{name} is a link. Skills cannot contain links."));
            }
            if md.is_dir() {
                stack.push(e.path());
                continue;
            }
            if files.len() >= MAX_FILES {
                return Err("A skill can have at most 64 files.".into());
            }
            if md.len() > MAX_FILE {
                return Err(format!("{name} is larger than 256 KB."));
            }
            total += md.len();
            if total > MAX_TOTAL {
                return Err("The skill is larger than 1 MB.".into());
            }
            let rel = e.path().strip_prefix(root).map_err(|_| "Path error.".to_string())?.to_string_lossy().replace('\\', "/");
            let bytes = std::fs::read(e.path()).map_err(|_| format!("{rel} could not be read."))?;
            let content = String::from_utf8(bytes).map_err(|_| format!("{rel} is not a text file."))?;
            files.push(SkillFile { path: rel, content });
        }
    }
    let folder_name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    Ok(FolderRead { folder_name, files })
}

pub fn export(home: &Path, target: &str, name: &str, files: &[SkillFile], confirmed: bool, project: Option<&str>, stamp: u64) -> Result<Exported, String> {
    if !confirmed {
        return Err("Nothing was written: this needs your yes on the card.".into());
    }
    if !valid_name(name) {
        return Err("That skill name is not allowed.".into());
    }
    if files.is_empty() || files.len() > MAX_FILES || files.iter().any(|f| !safe_rel(&f.path) || f.content.len() as u64 > MAX_FILE) {
        return Err("The skill's files are not safe to write.".into());
    }
    if files.iter().any(|file| crate::diagnostics::redact_serialized_text(&file.content) != file.content) {
        return Err("Remove passwords or other secrets from the skill before exporting.".into());
    }
    let dir = target_dir(home, target, name, project)?;
    let mut backup = None;
    if target == "cursor-rule" {
        if files.len() != 1 || files[0].path != format!("{name}.mdc") {
            return Err("A Cursor rule is one file.".into());
        }
        std::fs::create_dir_all(&dir).map_err(|_| "The rules folder could not be created.".to_string())?;
        let dest = dir.join(&files[0].path);
        if dest.exists() {
            let b = dir.join(format!("{name}.mdc.bak-{stamp}"));
            std::fs::rename(&dest, &b).map_err(|_| "The old rule could not be backed up.".to_string())?;
            backup = Some(b.display().to_string());
        }
        std::fs::write(&dest, &files[0].content).map_err(|_| "The rule could not be written.".to_string())?;
        return Ok(Exported { dir: dir.display().to_string(), backup });
    }
    if let Ok(md) = std::fs::symlink_metadata(&dir) {
        if md.file_type().is_symlink() {
            return Err("The destination is a link. Nothing was written.".into());
        }
        let b = dir.with_file_name(format!("{name}.bak-{stamp}"));
        std::fs::rename(&dir, &b).map_err(|_| "The existing copy could not be backed up.".to_string())?;
        backup = Some(b.display().to_string());
    }
    for f in files {
        let dest = dir.join(&f.path);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|_| "A folder could not be created.".to_string())?;
        }
        std::fs::write(&dest, &f.content).map_err(|_| format!("{} could not be written.", f.path))?;
    }
    Ok(Exported { dir: dir.display().to_string(), backup })
}

#[tauri::command]
pub async fn conductor_skills_read_folder(path: String) -> Result<FolderRead, String> {
    tauri::async_runtime::spawn_blocking(move || read_folder(Path::new(&path))).await.map_err(|_| "The folder could not be read.".to_string())?
}

#[tauri::command]
pub async fn conductor_skills_pick_folder(app: tauri::AppHandle) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    tauri::async_runtime::spawn_blocking(move || {
        app.dialog().file().set_title("Choose a skill folder").blocking_pick_folder()
            .map(|file| file.into_path().map(|path| path.to_string_lossy().into_owned()).map_err(|_| "Choose a local folder.".to_string())).transpose()
    }).await.map_err(|_| "The folder picker could not open.".to_string())?
}

#[tauri::command]
pub async fn conductor_skills_export(target: String, name: String, files: Vec<SkillFile>, confirmed: bool, project: Option<String>) -> Result<Exported, String> {
    let home = home()?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    tauri::async_runtime::spawn_blocking(move || export(&home, &target, &name, &files, confirmed, project.as_deref(), stamp)).await.map_err(|_| "The skill could not be copied.".to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(path: &str, content: &str) -> SkillFile {
        SkillFile { path: path.into(), content: content.into() }
    }

    #[test]
    fn names_and_paths_are_confined() {
        assert!(valid_name("plain-summary"));
        assert!(!valid_name("Plain"));
        assert!(!valid_name("a--b"));
        assert!(!valid_name("../x"));
        assert!(safe_rel("SKILL.md"));
        assert!(safe_rel("refs/notes.md"));
        assert!(!safe_rel("../evil"));
        assert!(!safe_rel("/etc/passwd"));
        assert!(!safe_rel(".hidden"));
        assert!(!safe_rel("a\\b"));
    }

    #[test]
    fn export_needs_confirmation_and_backs_up() {
        let home = tempfile::tempdir().unwrap();
        let files = vec![f("SKILL.md", "---\nname: demo\ndescription: d\n---\nbody\n")];
        assert!(export(home.path(), "claude-code", "demo", &files, false, None, 1).is_err());
        assert!(!home.path().join(".claude/skills/demo").exists(), "nothing written without a yes");
        let first = export(home.path(), "claude-code", "demo", &files, true, None, 1).unwrap();
        assert!(first.backup.is_none());
        assert!(home.path().join(".claude/skills/demo/SKILL.md").is_file());
        let second = export(home.path(), "claude-code", "demo", &files, true, None, 2).unwrap();
        assert!(second.backup.unwrap().ends_with("demo.bak-2"));
        assert!(home.path().join(".claude/skills/demo.bak-2/SKILL.md").is_file());
        assert!(export(home.path(), "agents", "demo", &[f("../x", "y")], true, None, 3).is_err());
        assert!(export(home.path(), "elsewhere", "demo", &files, true, None, 3).is_err());
    }

    #[test]
    fn read_folder_refuses_links_and_binaries() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("demo");
        std::fs::create_dir_all(root.join("refs")).unwrap();
        std::fs::write(root.join("SKILL.md"), "---\nname: demo\n---\n").unwrap();
        std::fs::write(root.join("refs/a.md"), "a").unwrap();
        std::fs::write(root.join(".DS_Store"), [0u8, 1, 2]).unwrap();
        let r = read_folder(&root).unwrap();
        assert_eq!(r.folder_name, "demo");
        assert_eq!(r.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), vec!["SKILL.md", "refs/a.md"]);
        std::fs::write(root.join("bin.md"), [0xffu8, 0xfe, 0x00]).unwrap();
        assert!(read_folder(&root).is_err());
        std::fs::remove_file(root.join("bin.md")).unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc/hosts", root.join("link.md")).unwrap();
            assert!(read_folder(&root).is_err());
        }
    }
}
