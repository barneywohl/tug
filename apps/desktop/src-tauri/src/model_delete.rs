//! Model removal stays relative to pinned directories, never a re-resolved path.
use std::{
    fs::File,
    io,
    path::{Component, Path},
};

fn refused() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "The model file or its folder changed. Refresh storage and try again.",
    )
}

pub struct Prepared {
    inner: platform::Prepared,
}

impl Prepared {
    pub fn new(root: &Path, path: &Path) -> io::Result<Self> {
        let relative = path.strip_prefix(root).map_err(|_| refused())?;
        if !root.is_absolute()
            || relative.as_os_str().is_empty()
            || relative
                .components()
                .any(|c| !matches!(c, Component::Normal(_)))
        {
            return Err(refused());
        }
        Ok(Self {
            inner: platform::Prepared::new(root, relative)?,
        })
    }

    // Preparation alone never arms deletion: callers can safely fail metadata
    // persistence and drop the target without removing any bytes.
    pub fn remove(self) -> io::Result<()> {
        self.inner.remove()
    }
}

#[cfg(unix)]
mod platform {
    use super::*;
    use std::{
        ffi::{CString, OsStr},
        fs::OpenOptions,
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::{
                ffi::OsStrExt,
                fs::{MetadataExt, OpenOptionsExt},
            },
        },
    };

    pub struct Prepared {
        parent: File,
        name: CString,
        file: File,
    }

    fn name(value: &OsStr) -> io::Result<CString> {
        CString::new(value.as_bytes()).map_err(|_| refused())
    }

    fn directory(file: &File, ancestor: bool) -> io::Result<()> {
        let m = file.metadata()?;
        let uid = unsafe { libc::geteuid() };
        if !m.is_dir()
            || (m.uid() != uid && !(ancestor && m.uid() == 0))
            || (m.mode() & 0o022 != 0 && !(ancestor && m.uid() == 0 && m.mode() & 0o1000 != 0))
        {
            return Err(refused());
        }
        Ok(())
    }

    fn open_dir(parent: &File, name: &CString, system_alias: bool) -> io::Result<File> {
        let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC;
        let mut fd =
            unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags | libc::O_NOFOLLOW) };
        if fd < 0 && system_alias {
            // macOS /var and /tmp are immutable-to-us, root-owned OS aliases.
            // User-owned aliases and aliases beneath the models root are refused.
            let mut m: libc::stat = unsafe { std::mem::zeroed() };
            let p = parent.metadata()?;
            if p.uid() == 0
                && p.mode() & 0o022 == 0
                && unsafe {
                    libc::fstatat(
                        parent.as_raw_fd(),
                        name.as_ptr(),
                        &mut m,
                        libc::AT_SYMLINK_NOFOLLOW,
                    )
                } == 0
                && m.st_uid == 0
                && m.st_mode & libc::S_IFMT == libc::S_IFLNK
            {
                fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags) };
            }
        }
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    impl Prepared {
        pub fn new(root: &Path, relative: &Path) -> io::Result<Self> {
            let mut parent = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
                .open("/")?;
            directory(&parent, true)?;
            for part in root.components() {
                match part {
                    Component::RootDir => {}
                    Component::Normal(part) => {
                        parent = open_dir(&parent, &name(part)?, true)?;
                        directory(&parent, true)?;
                    }
                    _ => return Err(refused()),
                }
            }
            directory(&parent, false)?;
            let mut parts = relative.components().peekable();
            while let Some(Component::Normal(part)) = parts.next() {
                let name = name(part)?;
                if parts.peek().is_some() {
                    parent = open_dir(&parent, &name, false)?;
                    directory(&parent, false)?;
                } else {
                    let fd = unsafe {
                        libc::openat(
                            parent.as_raw_fd(),
                            name.as_ptr(),
                            libc::O_RDONLY | libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                        )
                    };
                    if fd < 0 {
                        return Err(io::Error::last_os_error());
                    }
                    let file = unsafe { File::from_raw_fd(fd) };
                    let m = file.metadata()?;
                    if !m.is_file()
                        || m.uid() != unsafe { libc::geteuid() }
                        || m.mode() & 0o022 != 0
                    {
                        return Err(refused());
                    }
                    return Ok(Self { parent, name, file });
                }
            }
            Err(refused())
        }

        pub fn remove(self) -> io::Result<()> {
            let mut current: libc::stat = unsafe { std::mem::zeroed() };
            if unsafe {
                libc::fstatat(
                    self.parent.as_raw_fd(),
                    self.name.as_ptr(),
                    &mut current,
                    libc::AT_SYMLINK_NOFOLLOW,
                )
            } != 0
            {
                return Err(io::Error::last_os_error());
            }
            let expected = self.file.metadata()?;
            if current.st_dev as u64 != expected.dev()
                || current.st_ino as u64 != expected.ino()
                || current.st_mode & libc::S_IFMT != libc::S_IFREG
            {
                return Err(refused());
            }
            // unlinkat does not follow a replacement leaf symlink. Pinning its
            // parent prevents a parent swap from redirecting into an outside dir.
            if unsafe { libc::unlinkat(self.parent.as_raw_fd(), self.name.as_ptr(), 0) } != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::{
        fs::OpenOptions,
        os::windows::{
            fs::{MetadataExt, OpenOptionsExt},
            io::AsRawHandle,
        },
        path::PathBuf,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FileDispositionInfo, SetFileInformationByHandle, FILE_DISPOSITION_INFO,
    };

    pub struct Prepared {
        file: File,
    }

    fn pin_directory(path: &Path, ancestor: bool) -> io::Result<File> {
        let dir = OpenOptions::new()
            .read(true)
            .share_mode(1)
            .custom_flags(0x02200000)
            .open(path)?;
        let m = dir.metadata()?;
        if !m.is_dir() || m.file_attributes() & 0x400 != 0 {
            return Err(refused());
        }
        crate::paths::windows_check(&dir, path, crate::paths::windows_acl::user_profile().as_deref(), ancestor, false)?;
        Ok(dir)
    }

    impl Prepared {
        pub fn new(root: &Path, relative: &Path) -> io::Result<Self> {
            let path = root.join(relative);
            let mut prefix = PathBuf::new();
            let mut directories = Vec::new();
            let parent = path.parent().ok_or_else(refused)?;
            for part in parent.components() {
                match part {
                    Component::Prefix(p) => prefix.push(p.as_os_str()),
                    Component::RootDir => prefix.push(part.as_os_str()),
                    Component::Normal(p) => prefix.push(p),
                    _ => return Err(refused()),
                }
                if !prefix.is_absolute() {
                    continue;
                }
                // Real share-participating pins block replacement/reparse
                // mutation while the exact leaf handle is being acquired.
                directories.push(pin_directory(&prefix, !prefix.starts_with(root))?);
            }
            // DELETE | FILE_READ_ATTRIBUTES | READ_CONTROL. Do not use
            // DELETE_ON_CLOSE: saving metadata can still fail after this open.
            let file = OpenOptions::new()
                .access_mode(0x00010000 | 0x00000080 | 0x00020000)
                .share_mode(1)
                .custom_flags(0x00200000)
                .open(&path)?;
            let m = file.metadata()?;
            if !m.is_file() || m.file_attributes() & 0x400 != 0 {
                return Err(refused());
            }
            // Unlinking a managed hardlink must preserve its external source;
            // unlike truncation, removal does not require a single-link inode.
            crate::paths::windows_check(&file, &path, crate::paths::windows_acl::user_profile().as_deref(), false, false)?;
            // The validated DELETE-capable leaf is now authoritative. Its
            // disposition never resolves a parent path again. Release only
            // directory pins so atomic library persistence can proceed.
            drop(directories);
            Ok(Self { file })
        }

        pub fn remove(self) -> io::Result<()> {
            let info = FILE_DISPOSITION_INFO { DeleteFile: 1 };
            if unsafe {
                SetFileInformationByHandle(
                    self.file.as_raw_handle().cast(),
                    FileDispositionInfo,
                    (&info as *const FILE_DISPOSITION_INFO).cast(),
                    std::mem::size_of_val(&info) as u32,
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
            drop(self.file);
            Ok(())
        }
    }

    #[cfg(test)]
    #[test]
    fn acquisition_pins_deny_write_and_delete_access() {
        let dir = tempfile::tempdir().unwrap();
        let pin = pin_directory(dir.path(), false).unwrap();
        let open = |access| {
            OpenOptions::new()
                .access_mode(access)
                .share_mode(7)
                .custom_flags(0x02200000)
                .open(dir.path())
        };
        for access in [0x00000002, 0x00010000] {
            let error = open(access).unwrap_err();
            assert_eq!(
                error.raw_os_error(),
                Some(32),
                "pin must enforce sharing exclusion"
            );
        }
        drop(pin);
        for access in [0x00000002, 0x00010000] {
            drop(open(access).unwrap());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepared_drop_preserves_bytes_and_explicit_remove_deletes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("model.gguf");
        std::fs::write(&path, b"managed bytes").unwrap();
        drop(Prepared::new(dir.path(), &path).unwrap());
        assert_eq!(std::fs::read(&path).unwrap(), b"managed bytes");
        Prepared::new(dir.path(), &path).unwrap().remove().unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn pinned_parent_cannot_redirect_deletion() {
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().join("nested");
        std::fs::create_dir(&parent).unwrap();
        let path = parent.join("model.gguf");
        std::fs::write(&path, b"managed bytes").unwrap();
        let outside = tempfile::tempdir().unwrap();
        let sentinel = outside.path().join("model.gguf");
        std::fs::write(&sentinel, b"outside bytes").unwrap();
        let target = Prepared::new(dir.path(), &path).unwrap();
        let moved = dir.path().join("moved");
        #[cfg(unix)]
        {
            std::fs::rename(&parent, &moved).unwrap();
            std::os::unix::fs::symlink(outside.path(), &parent).unwrap();
            target.remove().unwrap();
            assert!(!moved.join("model.gguf").exists());
        }
        #[cfg(windows)]
        {
            if std::fs::rename(&parent, &moved).is_ok() {
                std::fs::create_dir(&parent).unwrap();
                std::fs::write(&path, b"replacement bytes").unwrap();
                target.remove().unwrap();
                assert!(!moved.join("model.gguf").exists());
                assert_eq!(std::fs::read(&path).unwrap(), b"replacement bytes");
            } else {
                target.remove().unwrap();
                assert!(!path.exists());
            }
        }
        assert_eq!(std::fs::read(&sentinel).unwrap(), b"outside bytes");
    }
}
