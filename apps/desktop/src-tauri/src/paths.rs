//! Where the app keeps its things. ONE place decides paths so the UI never
//! sees a raw filesystem path (W5 VETO: `displayLocationName()` never emits one).
//!
//! Layout under the app data dir:
//!   prefs.json        — the preferences store (read + write + read-back)
//!   downloads.json    — the download state machine (W2 F4 rail / W4 list)
//!   catalog.json      — the cached program list + `fetchedAt`
//!   egress.jsonl      — the append-only network journal (W5 privacy receipt)
//!   models/           — the DEFAULT downloads location (movable, W5 F10-2)

use std::path::{Path, PathBuf};
#[cfg(windows)]
#[path = "paths_windows.rs"]
pub(crate) mod windows_acl;

/// Credentials must be private even when the OS temporary directory has a
/// permissive inherited ACL (Unix tempfile already creates mode 0600).
pub fn private_tempfile(prefix: &str) -> std::io::Result<tempfile::NamedTempFile> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(prefix).suffix(".token");
    #[cfg(windows)] {
        let file = builder.make(windows_acl::create_private_file)?;
        windows_acl::check_private(file.as_file())?;
        Ok(file)
    }
    #[cfg(not(windows))] { builder.tempfile() }
}

/// Refuse directories another local user can replace entries in. New app
/// directories are private from creation; existing permissions are never changed.
pub fn private_dir(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)] {
        // Validate the lexical chain as well as its resolved destination. An
        // alias in another user's directory could otherwise be retargeted
        // after canonicalization. Root-owned OS aliases (/var on macOS) work.
        use std::os::unix::fs::MetadataExt;
        let absolute = if path.is_absolute() { path.to_path_buf() } else { std::env::current_dir()?.join(path) };
        for parent in absolute.ancestors().skip(1) {
            let link = match std::fs::symlink_metadata(parent) {
                Ok(m) => m,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            let uid = unsafe { libc::geteuid() };
            let meta = std::fs::metadata(parent)?;
            if (link.uid() != uid && link.uid() != 0) ||
                (meta.uid() != uid && meta.uid() != 0) ||
                (meta.mode() & 0o022 != 0 && !(meta.uid() == 0 && meta.mode() & 0o1000 != 0)) {
                return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "directory has an unsafe parent"));
            }
        }
    }
    #[cfg(unix)] {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true).mode(0o700).create(path)?;
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(path)?;
    let meta = std::fs::symlink_metadata(path)?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "data directory must not be a symlink"));
    }
    #[cfg(unix)] {
        use std::os::unix::fs::MetadataExt;
        if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o022 != 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "directory must be owned by you and not writable by other users"));
        }
        // Check ancestors too: a writable parent would allow replacing this
        // private directory between the ownership check and a later open.
        let canonical = path.canonicalize()?;
        for parent in canonical.ancestors().skip(1) {
            let m = std::fs::metadata(parent)?;
            let uid = unsafe { libc::geteuid() };
            if (m.uid() != uid && m.uid() != 0) || (m.mode() & 0o022 != 0 && !(m.uid() == 0 && m.mode() & 0o1000 != 0)) {
                return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "directory has an unsafe parent"));
            }
        }
    }
    #[cfg(windows)] {
        use std::os::windows::fs::OpenOptionsExt;
        let absolute = if path.is_absolute() { path.to_path_buf() } else { std::env::current_dir()?.join(path) };
        let profile = windows_acl::user_profile();
        let file = std::fs::OpenOptions::new().read(true).custom_flags(0x02200000).open(path)?;
        windows_check(&file, &absolute, profile.as_deref(), false, false)?;
        for parent in absolute.ancestors().skip(1) {
            let handle = std::fs::OpenOptions::new().read(true).custom_flags(0x02200000).open(parent)?;
            windows_check(&handle, parent, profile.as_deref(), true, false)?;
        }
    }
    Ok(())
}

/// Open without following a prepared symlink. Validate the opened inode before
/// any writes or truncation, including hard links and ownership.
pub fn open_owned(path: &Path, write: bool, append: bool) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(write).create(write).append(append);
    #[cfg(unix)] {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)] {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x00200000).share_mode(1); // OPEN_REPARSE_POINT; FILE_SHARE_READ only
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() { return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "expected a regular file")); }
    #[cfg(unix)] {
        use std::os::unix::fs::MetadataExt;
        let uid = unsafe { libc::geteuid() };
        if (meta.uid() != uid && (write || meta.uid() != 0)) || (write && meta.nlink() != 1) || meta.mode() & 0o022 != 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "file must be owned by you, unshared and not writable by other users"));
        }
    }
    #[cfg(windows)] {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 { return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "reparse points are refused")); }
    }
    #[cfg(windows)] {
        let absolute = if path.is_absolute() { path.to_path_buf() } else { std::env::current_dir()?.join(path) };
        windows_check(&file, &absolute, windows_acl::user_profile().as_deref(), false, write)?;
    }
    Ok(file)
}

/// App data in the user's own profile (%APPDATA%) gets the profile check;
/// any other location, including the profile root and above, stays strict.
#[cfg(windows)]
pub(crate) fn windows_check(file: &std::fs::File, path: &Path, profile: Option<&Path>, ancestor: bool, write: bool) -> std::io::Result<()> {
    match profile {
        Some(profile) if windows_acl::strictly_inside(path, profile) => windows_acl::check_in_profile(file, ancestor, write),
        _ => windows_acl::check(file, ancestor, write),
    }
}

/// Private review storage. Ordinary builds ignore this environment override.
pub fn review_data_dir(default: PathBuf) -> PathBuf {

    default
}

/// Cooperative, process-lifetime ownership of a data directory. Never unlink
/// the lock file: replacing its inode would permit two simultaneous owners.
/// Clones keep ownership alive until the last worker/runtime has stopped.
#[derive(Clone)]
pub struct DataDirOwner {
    _file: std::sync::Arc<std::fs::File>,
    data: PathBuf,
}

impl DataDirOwner {
    pub fn acquire(data: &Path) -> std::io::Result<Self> {
        private_dir(data)?;
        let data = std::fs::canonicalize(data)?;
        let mut file = open_owned(&data.join("data-dir.lock"), true, false)?;
        use std::io::{Read, Seek, Write};
        fs2::FileExt::try_lock_exclusive(&file).map_err(|e| {
            std::io::Error::new(e.kind(), {
                let mut pid = String::new();
                let _ = file.read_to_string(&mut pid);
                let pid = pid.trim().parse::<u32>().map(|p| p.to_string()).unwrap_or_else(|_| "unknown".into());
                format!("The data directory is busy (owner PID {pid}). Stop that process or use --data-dir with a different path. Lock error: {e}")
            })
        })?;
        file.set_len(0)?;
        file.rewind()?;
        writeln!(file, "{}", std::process::id())?;
        file.sync_all()?;
        Ok(Self { _file: std::sync::Arc::new(file), data })
    }

    pub fn owns(&self, data: &Path) -> bool {
        std::fs::canonicalize(data).map(|p| p == self.data).unwrap_or(false)
    }
}


/// Same XDG/roaming-data base as Tauri, with an isolated headless store so a
/// VM agent and the GUI cannot overwrite each other's download state.
#[cfg(any(not(target_os = "macos"), feature = "headless-core", test))]
pub fn headless_data_dir() -> Result<PathBuf, String> {
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME")
        .map(|p| PathBuf::from(p).join("Library/Application Support"));
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from).filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".local/share")));
    base.map(|p| p.join("xyz.huggingbay.desktop/headless"))
        .ok_or_else(|| "cannot locate app data; pass --data-dir PATH".into())
}

/// Honor translated/custom XDG Downloads paths without evaluating shell text.
#[cfg(target_os = "linux")]
pub fn linux_downloads_dir() -> Option<PathBuf> {
    std::process::Command::new("xdg-user-dir").arg("DOWNLOAD").output().ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| PathBuf::from(s.trim())).filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join("Downloads")))
}

#[derive(Debug, Clone)]
pub struct Dirs {
    pub data: PathBuf,
}

impl Dirs {
    pub fn new(data: PathBuf) -> Self {
        Dirs { data }
    }

    pub fn prefs_file(&self) -> PathBuf {
        self.data.join("prefs.json")
    }
    pub fn downloads_file(&self) -> PathBuf {
        self.data.join("downloads.json")
    }
    pub fn catalog_file(&self) -> PathBuf {
        self.data.join("catalog.json")
    }
    /// BHD-DESK-LW-1 — program id → first-seen epoch (this install's sightings).
    pub fn catalog_first_seen_file(&self) -> PathBuf {
        self.data.join("catalog_first_seen.json")
    }
    pub fn egress_file(&self) -> PathBuf {
        self.data.join("egress.jsonl")
    }
    pub fn crash_reports_file(&self) -> PathBuf {
        self.data.join("crash_reports.jsonl")
    }
    /// W4's library list lives beside ours; the corrupt-DB rebuild (W5) reads it.
    pub fn library_file(&self) -> PathBuf {
        self.data.join("library.json")
    }
    pub fn default_models_dir(&self) -> PathBuf {
        self.data.join("models")
    }
    /// Shared immutable blob store (GUI + `hbay`), separate from mutable state.
    pub fn shared_blob_store_root(&self) -> PathBuf {
        crate::blob_store::default_shared_root_for_data(&self.data)
    }
}

/// The display name for a downloads location (L-W5-8): `This Mac` / `This PC`
/// when it sits on the boot volume, else the volume's own name. NEVER a path.
pub fn display_location_name(path: &Path, os_family: &str) -> String {
    let machine = match os_family {
        "macos" => "This Mac",
        "windows" => "This PC",
        _ => "This device",
    };
    match volume_name_for(path) {
        Some(name) => name,
        None => machine.to_string(),
    }
}

/// The name of a non-boot volume the path lives on (macOS `/Volumes/<Name>`,
/// Windows drive letter). Returns None for the boot volume.
pub fn volume_name_for(path: &Path) -> Option<String> {
    if let Some(cloud) = crate::win_paths::cloud_location_label(path) {
        return Some(cloud);
    }
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix("/Volumes/") {
        let name = rest.split('/').next().unwrap_or("").trim();
        if !name.is_empty() {
            return Some(name.to_string());
        }
    }
    // Windows: a drive letter other than the system drive.
    if cfg!(target_os = "windows") {
        let sys = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        if s.len() >= 2 && s.as_bytes()[1] == b':' && !s.to_uppercase().starts_with(&sys.to_uppercase()) {
            return Some(format!("{} drive", &s[..2].to_uppercase()));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn sec2_windows_private_store_accepts_legitimate_writes() {
        let dir = tempfile::tempdir().unwrap();
        let _owner = DataDirOwner::acquire(dir.path()).unwrap();
        let prefs = dir.path().join("prefs.json");
        crate::prefs::write_atomic(&prefs, &serde_json::json!({"ok":true})).unwrap();
        assert_eq!(std::fs::read(&prefs).unwrap(), b"{\n  \"ok\": true\n}");
        let mut file = open_owned(&dir.path().join("model.gguf.part"), true, true).unwrap();
        use std::io::Write;
        file.write_all(b"safe partial").unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn sec2_windows_hardlink_cannot_clobber_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let victim = dir.path().join("victim");
        std::fs::write(&victim, b"keep me").unwrap();
        std::fs::hard_link(&victim, dir.path().join("data-dir.lock")).unwrap();
        assert!(DataDirOwner::acquire(dir.path()).is_err());
        assert_eq!(std::fs::read(&victim).unwrap(), b"keep me");
    }

    #[cfg(windows)]
    fn icacls(path: &Path, args: &[&str]) {
        let status = std::process::Command::new("icacls").arg(path).args(args).stdout(std::process::Stdio::null()).status().unwrap();
        assert!(status.success(), "icacls {args:?}");
    }

    // Some Windows sandboxes grant a restricted group
    // Modify on AppData and Roaming. Task history must still save there.
    // Still refused: the same grant outside the profile, a broad group's
    // grant, a grant placed directly on the data, and a junction (which gets
    // the strict check and inherits the sandbox grant).
    #[cfg(windows)]
    #[test]
    fn windows_profile_sandbox_grants_keep_task_history_working() {
        use std::os::windows::fs::OpenOptionsExt;
        // A real, resolvable non-broad group keeps icacls from rejecting a made-up SID.
        const SANDBOX: &str = "*S-1-5-32-555"; // Builtin Remote Desktop Users
        let profile = windows_acl::user_profile().unwrap();
        let base = tempfile::tempdir_in(&profile).unwrap();
        assert!(windows_acl::strictly_inside(base.path(), &profile));
        let roaming = base.path().join("Roaming");
        std::fs::create_dir(&roaming).unwrap();
        icacls(&roaming, &["/grant", &format!("{SANDBOX}:(OI)(CI)M")]);
        let data = roaming.join("xyz.huggingbay.desktop");
        private_dir(&data).unwrap();
        let revision = crate::tug_ledger::save(&data, serde_json::json!([{"id":"t1","phase":"done"}]), "empty").unwrap();
        let loaded = crate::tug_ledger::load(&data).unwrap();
        assert_eq!(loaded["records"][0]["id"], "t1");
        assert_eq!(loaded["revision"], revision);
        let index = crate::tug_ledger::load_index(&data).unwrap();
        crate::tug_ledger::save_index(&data, index["index"].clone(), index["revision"].as_str().unwrap()).unwrap();

        // The file picker and persisted stores use canonical (verbatim) paths.
        // Exercise the real ACL check and streaming hash, not a path validator stub.
        let model = data.join("review-model.gguf");
        std::fs::write(&model, b"abc").unwrap();
        let canonical_model = model.canonicalize().unwrap();
        assert!(windows_acl::strictly_inside(&canonical_model, &profile));
        let (hash, bytes) = crate::verify::sha256_file(&canonical_model, |_, _| {}).unwrap();
        assert_eq!(hash, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(bytes, 3);

        let handle = std::fs::OpenOptions::new().read(true).custom_flags(0x02200000).open(&roaming).unwrap();
        assert!(windows_check(&handle, &roaming, None, true, false).is_err(), "outside the profile the grant is refused");

        let history = data.join("tug-tasks.json");
        icacls(&history, &["/grant", &format!("{SANDBOX}:M")]);
        assert!(open_owned(&history, false, false).is_err(), "explicit foreign grant on the data is refused");

        let elsewhere = base.path().join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        let junction = roaming.join("junction");
        let status = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&junction).arg(&elsewhere)
            .stdout(std::process::Stdio::null()).status().unwrap();
        assert!(status.success());
        assert!(private_dir(&junction.join("data")).is_err(), "a junction gets the strict check");

        let shared = base.path().join("Shared");
        std::fs::create_dir(&shared).unwrap();
        icacls(&shared, &["/grant", "*S-1-1-0:(OI)(CI)M"]);
        assert!(private_dir(&shared.join("data")).is_err(), "Everyone's grant is refused in the profile too");
        let public_model = shared.join("untrusted.gguf");
        std::fs::write(&public_model, b"abc").unwrap();
        assert!(open_owned(&public_model.canonicalize().unwrap(), false, false).is_err(), "canonical paths must still refuse broad write grants");
    }

    #[cfg(unix)]
    #[test]
    fn sec2_prepared_symlink_or_hardlink_cannot_clobber_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let victim = dir.path().join("victim");
        std::fs::write(&victim, b"keep me").unwrap();
        let lock = dir.path().join("data-dir.lock");
        std::os::unix::fs::symlink(&victim, &lock).unwrap();
        assert!(DataDirOwner::acquire(dir.path()).is_err());
        assert_eq!(std::fs::read(&victim).unwrap(), b"keep me");
        std::fs::remove_file(&lock).unwrap();
        std::fs::hard_link(&victim, &lock).unwrap();
        assert!(DataDirOwner::acquire(dir.path()).is_err());
        assert_eq!(std::fs::read(&victim).unwrap(), b"keep me");
        let part = dir.path().join("model.gguf.part");
        std::os::unix::fs::symlink(&victim, &part).unwrap();
        assert!(open_owned(&part, true, true).is_err());
        assert_eq!(std::fs::read(&victim).unwrap(), b"keep me");
    }
    #[cfg(unix)]
    #[test]
    fn sec2_shared_or_foreign_owned_root_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(DataDirOwner::acquire(dir.path()).is_err());
        assert!(!dir.path().join("data-dir.lock").exists());
        // / is root-owned; a normal user's custom store must not claim it.
        if unsafe { libc::geteuid() } != 0 { assert!(DataDirOwner::acquire(Path::new("/")).is_err()); }
    }

    #[cfg(unix)]
    #[test]
    fn sec2_intermediate_alias_in_writable_parent_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let base = tempfile::tempdir().unwrap();
        let safe = base.path().join("safe");
        private_dir(&safe).unwrap();
        let shared = base.path().join("shared");
        std::fs::create_dir(&shared).unwrap();
        std::os::unix::fs::symlink(&safe, shared.join("alias")).unwrap();
        std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(private_dir(&shared.join("alias").join("data")).is_err());
        assert!(!safe.join("data").exists());
    }

    #[test]
    fn ownership_is_exclusive_and_last_clone_releases_it() {
        let dir = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let owner = DataDirOwner::acquire(dir.path()).unwrap();
        assert!(owner.owns(dir.path()));
        assert!(!owner.owns(other.path()));
        let clone = owner.clone();
        assert!(DataDirOwner::acquire(&dir.path().join(".")).is_err());
        assert!(DataDirOwner::acquire(other.path()).is_ok());
        #[cfg(unix)]
        {
            let alias = other.path().join("alias");
            std::os::unix::fs::symlink(dir.path(), &alias).unwrap();
            assert!(owner.owns(&alias));
            assert!(DataDirOwner::acquire(&alias).is_err());
        }
        drop(owner);
        assert!(DataDirOwner::acquire(dir.path()).is_err());
        drop(clone);
        assert!(DataDirOwner::acquire(dir.path()).is_ok());
        assert!(dir.path().join("data-dir.lock").exists());
    }

    #[test]
    fn boot_volume_is_the_machine_never_a_path() {
        let d = display_location_name(Path::new("/Users/x/Library/Application Support/hb/models"), "macos");
        assert_eq!(d, "This Mac");
        assert!(!d.contains('/'));
        assert_eq!(display_location_name(Path::new("/tmp/x"), "windows"), "This PC");
    }

    #[test]
    fn external_volume_uses_its_own_name() {
        assert_eq!(display_location_name(Path::new("/Volumes/External SSD/hb"), "macos"), "External SSD");
        assert_eq!(volume_name_for(Path::new("/Volumes/")), None);
    }

    #[test]
    fn onedrive_folder_uses_cloud_label_not_a_path() {
        let p = Path::new(r"C:\Users\ada\OneDrive\Hugging Bay\models");
        assert_eq!(display_location_name(p, "windows"), "OneDrive");
        assert!(!display_location_name(p, "windows").contains('\\'));
    }

    #[test]
    fn dirs_layout() {
        let d = Dirs::new(PathBuf::from("/x"));
        assert_eq!(d.prefs_file(), PathBuf::from("/x/prefs.json"));
        assert_eq!(d.default_models_dir(), PathBuf::from("/x/models"));
        assert_eq!(d.shared_blob_store_root(), PathBuf::from("/x/shared-store/v1"));
        assert_eq!(Dirs::new(PathBuf::from("/x/headless")).shared_blob_store_root(), d.shared_blob_store_root());
    }

    #[test]
    fn headless_store_is_under_gui_data_base() {
        if let Ok(headless) = headless_data_dir() {
            let tail = headless.file_name().and_then(|n| n.to_str()).unwrap_or("");
            assert_eq!(tail, "headless");
            assert!(
                headless.to_string_lossy().contains("xyz.huggingbay.desktop"),
                "headless data must stay beside the GUI store"
            );
        }
    }
}
