//! Hold exclusive ownership of the application profile for the process lifetime.
use std::{fs::File, path::Path, sync::OnceLock};

static OWNER: OnceLock<File> = OnceLock::new();

fn lock(data: &Path) -> std::io::Result<File> {
    crate::paths::private_dir(data)?;
    let file = crate::paths::open_owned(&data.join("profile-owner.lock"), true, false)?;
    fs2::FileExt::try_lock_exclusive(&file)?;
    Ok(file)
}

pub(super) fn acquire(data: &Path) -> std::io::Result<()> {
    if OWNER.get().is_none() {
        let file = lock(data)?;
        let _ = OWNER.set(file);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn independent_owners_cannot_mutate_the_same_profile() {
        let dir = tempfile::tempdir().unwrap();
        let first = lock(dir.path()).unwrap();
        assert!(lock(dir.path()).is_err());
        drop(first);
        assert!(lock(dir.path()).is_ok());
    }
}
