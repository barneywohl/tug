//! Windows equivalent of UID/mode checks: inspect the opened object's owner
//! and reject write grants to anyone except this user, SYSTEM and Administrators.
use std::{fs::File, io, os::windows::{ffi::OsStrExt, io::{AsRawHandle, FromRawHandle}}, path::Path, ptr};
use windows_sys::Win32::{
    Foundation::{CloseHandle, LocalFree, INVALID_HANDLE_VALUE},
    Security::{*, Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SE_FILE_OBJECT}},
    System::Threading::{GetCurrentProcess, OpenProcessToken},
    Storage::FileSystem::{CreateFileW, GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_SHARE_DELETE},
};

fn refused() -> io::Error { io::Error::new(io::ErrorKind::PermissionDenied, "data must be owned by you and not writable by other users") }

pub fn check(file: &File, ancestor: bool, write: bool) -> io::Result<()> {
    check_access(file, ancestor, write, false, Grants::Strict)
}

/// Inside the signed-in user's own profile, below its protected root.
/// Sandboxing tools can add write grants
/// to AppData, and only the user or an administrator can add those grants.
/// They don't make the profile shared with other people, so the app's own
/// data must keep working there.
/// Still required: the object is owned by this user (an ancestor may also be
/// owned by SYSTEM or Administrators, as in the strict check). A write handle
/// must have a single link. Object and callback allow ACEs are refused, and so
/// is a write grant to a broad group (Everyone, Users, Authenticated Users,
/// Interactive, Guests, Anonymous). A directory between the profile root and
/// the data may carry other grants. The data itself may only inherit them; a
/// grant placed directly on it is refused. A reparse point gets the strict
/// check. Accepted trade-off: a sandbox the user granted Modify on AppData
/// can still edit or delete the history files. Planted replacements owned by
/// that sandbox account are refused by the owner check.
pub fn check_in_profile(file: &File, ancestor: bool, write: bool) -> io::Result<()> {
    use std::os::windows::fs::MetadataExt;
    if file.metadata()?.file_attributes() & 0x400 != 0 { return check(file, ancestor, write); }
    check_access(file, ancestor, write, false, if ancestor { Grants::ProfileAncestor } else { Grants::ProfileInherited })
}

/// True when `path` lies strictly below `profile`. The profile root itself
/// and anything above it keep the strict check. Comparison is component-wise
/// and ignores case, like NTFS. A `..` or `.` component is never trusted.
pub fn strictly_inside(path: &Path, profile: &Path) -> bool {
    use std::path::{Component, Prefix};
    if !profile.is_absolute() || !path.is_absolute() { return false; }
    let plain = |p: &Path| p.components().all(|c| !matches!(c, Component::ParentDir | Component::CurDir))
        && !p.as_os_str().to_string_lossy().split(['\\', '/']).any(|part| part == "." || part == "..");
    if !plain(path) || !plain(profile) { return false; }
    let fold = |c: Component| match c {
        // canonicalize() returns verbatim prefixes; the token's profile path does not.
        Component::Prefix(p) => match p.kind() {
            Prefix::Disk(d) | Prefix::VerbatimDisk(d) => format!("disk:{}", d.to_ascii_lowercase()),
            Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => format!("unc:{}/{}", server.to_string_lossy().to_lowercase(), share.to_string_lossy().to_lowercase()),
            _ => c.as_os_str().to_string_lossy().to_lowercase(),
        },
        _ => c.as_os_str().to_string_lossy().to_lowercase(),
    };
    let mut inner = path.components();
    for part in profile.components() {
        match inner.next() { Some(c) if fold(c) == fold(part) => {}, _ => return false }
    }
    inner.next().is_some()
}

/// The signed-in user's profile folder, read from the process token rather
/// than USERPROFILE, which a launcher could set to a drive root.
pub fn user_profile() -> Option<std::path::PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    unsafe {
        let mut token = ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 { return None; }
        let mut buffer = [0u16; 1024];
        let mut size = buffer.len() as u32;
        let ok = windows_sys::Win32::UI::Shell::GetUserProfileDirectoryW(token, buffer.as_mut_ptr(), &mut size);
        CloseHandle(token);
        if ok == 0 || size == 0 { return None; }
        let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
        let path = std::path::PathBuf::from(std::ffi::OsString::from_wide(&buffer[..len]));
        path.is_absolute().then_some(path)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Grants { Strict, ProfileAncestor, ProfileInherited }

pub fn check_private(file: &File) -> io::Result<()> {
    check_access(file, false, true, true, Grants::Strict)
}

/// A protected DACL is supplied to CREATE_NEW, before any secret is written.
/// chmod/mode(0600) alone does not restrict inherited Windows permissions.
pub fn create_private_file(path: &Path) -> io::Result<File> {
    create_with_dacl(path, "D:P(A;;GA;;;OW)(A;;GA;;;SY)(A;;GA;;;BA)")
}

/// Team browser cookies and its ledger must never inherit broad profile ACEs.
/// Existing directories are verified, not silently re-permissioned.
pub fn private_team_directory(path: &Path) -> io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let name: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let sddl: Vec<u16> = "D:P(A;OICI;GA;;;OW)(A;OICI;GA;;;SY)(A;OICI;GA;;;BA)\0".encode_utf16().collect();
    unsafe {
        let mut descriptor = ptr::null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), 1, &mut descriptor, ptr::null_mut()) == 0 { return Err(io::Error::last_os_error()); }
        let attributes = SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: descriptor, bInheritHandle: 0 };
        let ok = windows_sys::Win32::Storage::FileSystem::CreateDirectoryW(name.as_ptr(), &attributes);
        let error = io::Error::last_os_error();
        LocalFree(descriptor);
        if ok == 0 && error.raw_os_error() != Some(183) { return Err(error); }
    }
    let file = std::fs::OpenOptions::new().read(true).custom_flags(0x02200000).open(path)?;
    use std::os::windows::fs::MetadataExt;
    if file.metadata()?.file_attributes() & 0x400 != 0 { return Err(refused()); }
    check_private(&file)
}

/// tug-windows-ux-r2: the Team owned-process registry is appended to by the helper while the app keeps its handle
/// open. Without FILE_SHARE_WRITE the helper's append open failed with a sharing violation and the helper exited 1 on
/// every start ("Team disconnected"). Same private DACL; only write sharing is added.
pub fn create_private_shared_file(path: &Path) -> io::Result<File> {
    create_with_dacl_share(path, "D:P(A;;GA;;;OW)(A;;GA;;;SY)(A;;GA;;;BA)", FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
}

fn create_with_dacl(path: &Path, sddl: &str) -> io::Result<File> {
    create_with_dacl_share(path, sddl, FILE_SHARE_READ | FILE_SHARE_DELETE)
}

fn create_with_dacl_share(path: &Path, sddl: &str, share: u32) -> io::Result<File> {
    let name: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let sddl: Vec<u16> = sddl.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let mut descriptor = ptr::null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), 1, &mut descriptor, ptr::null_mut()) == 0 {
            return Err(io::Error::last_os_error());
        }
        let attributes = SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor, bInheritHandle: 0 };
        let handle = CreateFileW(name.as_ptr(), 0xc0000000, share,
            &attributes, CREATE_NEW, FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT, ptr::null_mut());
        let error = io::Error::last_os_error();
        LocalFree(descriptor);
        if handle == INVALID_HANDLE_VALUE { return Err(error); }
        Ok(File::from_raw_handle(handle.cast()))
    }
}

fn check_access(file: &File, ancestor: bool, write: bool, private: bool, grants: Grants) -> io::Result<()> {
    // All pointers are produced by the Windows security APIs, kept alive until
    // after SID/ACL inspection, then released with their matching Win32 APIs.
    unsafe {
        if write {
            let mut info: BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
            if GetFileInformationByHandle(file.as_raw_handle().cast(), &mut info) == 0 { return Err(io::Error::last_os_error()); }
            if info.nNumberOfLinks != 1 { return Err(refused()); }
        }
        let mut token = ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 { return Err(io::Error::last_os_error()); }
        let mut needed = 0;
        GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut needed);
        let mut storage = vec![0usize; (needed as usize + std::mem::size_of::<usize>() - 1) / std::mem::size_of::<usize>()];
        let ok = GetTokenInformation(token, TokenUser, storage.as_mut_ptr().cast(), needed, &mut needed);
        CloseHandle(token);
        if ok == 0 { return Err(io::Error::last_os_error()); }
        let user = (*(storage.as_ptr() as *const TOKEN_USER)).User.Sid;
        let mut owner = ptr::null_mut();
        let mut dacl = ptr::null_mut();
        let mut descriptor = ptr::null_mut();
        let status = GetSecurityInfo(file.as_raw_handle().cast(), SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION, &mut owner, ptr::null_mut(), &mut dacl, ptr::null_mut(), &mut descriptor);
        if status != 0 { return Err(io::Error::from_raw_os_error(status as i32)); }
        let result = (|| {
            if owner.is_null() || dacl.is_null() { return Err(refused()); }
            let mut system = [0usize; 16];
            let mut admins = [0usize; 16];
            let mut owner_rights = [0usize; 16];
            let mut size = std::mem::size_of_val(&system) as u32;
            if CreateWellKnownSid(WinLocalSystemSid, ptr::null_mut(), system.as_mut_ptr().cast(), &mut size) == 0 { return Err(refused()); }
            size = std::mem::size_of_val(&admins) as u32;
            if CreateWellKnownSid(WinBuiltinAdministratorsSid, ptr::null_mut(), admins.as_mut_ptr().cast(), &mut size) == 0 { return Err(refused()); }
            size = std::mem::size_of_val(&owner_rights) as u32;
            if CreateWellKnownSid(WinCreatorOwnerRightsSid, ptr::null_mut(), owner_rights.as_mut_ptr().cast(), &mut size) == 0 { return Err(refused()); }
            // Windows owns C:\ with the protected TrustedInstaller service
            // SID. Resolve it locally; it is trusted only for OS ancestors.
            let service: Vec<u16> = "NT SERVICE\\TrustedInstaller\0".encode_utf16().collect();
            let mut installer = [0usize; 16];
            let mut installer_size = std::mem::size_of_val(&installer) as u32;
            let mut domain = [0u16; 256];
            let mut domain_size = domain.len() as u32;
            let mut sid_type = 0;
            let has_installer = LookupAccountNameW(ptr::null(), service.as_ptr(), installer.as_mut_ptr().cast(),
                &mut installer_size, domain.as_mut_ptr(), &mut domain_size, &mut sid_type) != 0;
            // Broad groups stay refused in the profile scope too.
            let mut broad = [[0usize; 16]; 6];
            for (slot, kind) in broad.iter_mut().zip([WinWorldSid, WinAuthenticatedUserSid, WinBuiltinUsersSid,
                WinInteractiveSid, WinBuiltinGuestsSid, WinAnonymousSid]) {
                let mut size = std::mem::size_of_val(slot) as u32;
                if CreateWellKnownSid(kind, ptr::null_mut(), slot.as_mut_ptr().cast(), &mut size) == 0 { return Err(refused()); }
            }
            let mut is_broad = |sid| broad.iter_mut().any(|b| EqualSid(sid, b.as_mut_ptr().cast()) != 0);
            let mut trusted = |sid| EqualSid(sid, user) != 0 || EqualSid(sid, system.as_mut_ptr().cast()) != 0 ||
                EqualSid(sid, admins.as_mut_ptr().cast()) != 0 ||
                EqualSid(sid, owner_rights.as_mut_ptr().cast()) != 0 ||
                (ancestor && has_installer && EqualSid(sid, installer.as_mut_ptr().cast()) != 0);
            if EqualSid(owner, user) == 0 && !(ancestor && trusted(owner)) { return Err(refused()); }
            let mut info: ACL_SIZE_INFORMATION = std::mem::zeroed();
            if GetAclInformation(dacl, (&mut info as *mut ACL_SIZE_INFORMATION).cast(), std::mem::size_of_val(&info) as u32, AclSizeInformation) == 0 { return Err(refused()); }
            for index in 0..info.AceCount {
                let mut raw = ptr::null_mut();
                if GetAce(dacl, index, &mut raw) == 0 { return Err(refused()); }
                let header = &*raw.cast::<ACE_HEADER>();
                if header.AceFlags & 0x08 != 0 { continue; } // INHERIT_ONLY_ACE does not apply here
                if header.AceType == 0 { // ACCESS_ALLOWED_ACE_TYPE
                    let ace = &*raw.cast::<ACCESS_ALLOWED_ACE>();
                    // Generic/file write, append, delete, WRITE_DAC/WRITE_OWNER.
                    // Parent directories may grant creation of new children,
                    // but must not grant replacement/deletion of our entry.
                    let write_mask = if private { 0xf00f01ff } else if ancestor { 0x500d0040 } else { 0x500d0156 };
                    if ace.Mask & write_mask != 0 {
                        let sid = (&ace.SidStart as *const u32).cast_mut().cast();
                        let tolerated = !is_broad(sid) && match grants {
                            Grants::Strict => false,
                            Grants::ProfileAncestor => true,
                            Grants::ProfileInherited => header.AceFlags & 0x10 != 0, // INHERITED_ACE
                        };
                        if !tolerated && !trusted(sid) { return Err(refused()); }
                    }
                } else if matches!(header.AceType, 5 | 9 | 11) {
                    // Object/callback allow ACEs need richer evaluation; refuse.
                    return Err(refused());
                }
            }
            Ok(())
        })();
        LocalFree(descriptor);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sec2_windows_credentials_refuse_public_read_and_are_private_at_creation() {
        let dir = tempfile::tempdir().unwrap();
        let public = create_with_dacl(&dir.path().join("public"), "D:P(A;;GA;;;OW)(A;;GR;;;WD)").unwrap();
        assert!(check_private(&public).is_err());
        let private = create_private_file(&dir.path().join("private")).unwrap();
        check_private(&private).unwrap();
        assert!(create_private_file(&dir.path().join("private")).is_err());
    }

    #[test]
    fn team_registry_accepts_the_helpers_append_while_the_app_holds_it() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let held = create_private_file(&dir.path().join("exclusive")).unwrap();
        assert!(std::fs::OpenOptions::new().append(true).open(dir.path().join("exclusive")).is_err());
        drop(held);
        let held = create_private_shared_file(&dir.path().join("registry")).unwrap();
        check_private(&held).unwrap();
        let mut helper = std::fs::OpenOptions::new().append(true).open(dir.path().join("registry")).unwrap();
        helper.write_all(b"{}\n").unwrap();
        drop(held);
    }

    #[test]
    fn profile_scope_is_strictly_below_the_profile_root() {
        let profile = Path::new(r"C:\Users\ada");
        assert!(strictly_inside(Path::new(r"C:\Users\ada\AppData\Roaming\xyz.huggingbay.desktop"), profile));
        assert!(strictly_inside(Path::new(r"c:\users\ADA\AppData"), profile));
        assert!(strictly_inside(Path::new(r"\\?\C:\Users\ada\AppData"), profile));
        assert!(strictly_inside(Path::new(r"C:\Users\ada\AppData"), Path::new(r"\\?\C:\Users\ada")));
        assert!(!strictly_inside(Path::new(r"\\?\C:\Users\ada"), profile));
        assert!(!strictly_inside(Path::new(r"\\?\C:\Users\adam\AppData"), profile));
        assert!(!strictly_inside(Path::new(r"\\?\C:\Users\ada\..\bob\AppData"), profile));
        assert!(!strictly_inside(Path::new(r"\\?\C:\Users\ada\.\AppData"), profile));
        assert!(!strictly_inside(Path::new(r"\\.\C:\Users\ada\AppData"), profile));
        let network = Path::new(r"\\server\share\ada");
        assert!(strictly_inside(Path::new(r"\\?\UNC\SERVER\share\ada\AppData"), network));
        assert!(!strictly_inside(Path::new(r"\\?\UNC\server\other\ada\AppData"), network));
        assert!(!strictly_inside(Path::new(r"C:\Users\ada"), profile));
        assert!(!strictly_inside(Path::new(r"C:\Users"), profile));
        assert!(!strictly_inside(Path::new(r"C:\Users\adam\AppData"), profile));
        assert!(!strictly_inside(Path::new(r"C:\Users\ada\..\bob\AppData"), profile));
        assert!(!strictly_inside(Path::new(r"C:\Users\ada\.\AppData"), profile));
        assert!(!strictly_inside(Path::new(r"D:\Users\ada\AppData"), profile));
        assert!(!strictly_inside(Path::new(r"AppData\Roaming"), profile));
        assert!(!strictly_inside(Path::new(r"C:\Users\ada\AppData"), Path::new(r"Users\ada")));
    }
}
