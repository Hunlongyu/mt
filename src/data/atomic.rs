//! Small configuration files. Version checks and serialization belong to
//! the owning module. The sibling lock stays valid across file replacement.
use std::{
    fs::{self, File},
    io::{self, ErrorKind, Read, Write},
    path::Path,
};
use tempfile::NamedTempFile;

pub(crate) fn read(path: &Path, limit: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take((limit as u64).saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(bytes)
}

pub(crate) fn stage(root: &Path, bytes: &[u8]) -> io::Result<NamedTempFile> {
    let mut file = NamedTempFile::new_in(root)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    Ok(file)
}

pub(crate) struct Profile {
    pub file: &'static str,
    pub backup: Option<&'static str>,
    pub lock: &'static str,
    pub limit: usize,
    pub write_error: &'static str,
    pub conflict: &'static str,
    pub busy: &'static str,
}

impl Profile {
    pub(crate) fn load(
        &self,
        root: &Path,
        invalid: &'static str,
        missing: &'static str,
    ) -> Result<Option<Vec<u8>>, &'static str> {
        match read(&root.join(self.file), self.limit) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == ErrorKind::NotFound => {
                if let Some(backup) = self.backup
                    && root.join(backup).try_exists().map_err(|_| invalid)?
                {
                    return Err(missing);
                }
                Ok(None)
            }
            Err(_) => Err(invalid),
        }
    }

    pub(crate) fn save(
        &self,
        root: &Path,
        revision: &mut Option<blake3::Hash>,
        bytes: &[u8],
    ) -> Result<(), &'static str> {
        self.save_using(root, revision, bytes, stage)
    }

    fn save_using(
        &self,
        root: &Path,
        revision: &mut Option<blake3::Hash>,
        bytes: &[u8],
        write_temp: impl Fn(&Path, &[u8]) -> io::Result<NamedTempFile>,
    ) -> Result<(), &'static str> {
        let error = self.write_error;
        if bytes.len() > self.limit {
            return Err(error);
        }
        fs::create_dir_all(root).map_err(|_| error)?;
        let guard = File::options()
            .create(true)
            .write(true)
            .truncate(false)
            .open(root.join(self.lock))
            .map_err(|_| error)?;
        guard.try_lock().map_err(|_| self.busy)?;
        let read_current = || self.load(root, error, self.conflict);
        let current = read_current()?;
        if current.as_deref().map(blake3::hash) != *revision {
            return Err(self.conflict);
        }
        if current.as_deref() == Some(bytes) {
            return Ok(());
        }
        let path = root.join(self.file);
        let pending = write_temp(root, bytes).map_err(|_| error)?;
        let backup = match (self.backup, &current) {
            (Some(name), Some(old)) => Some((name, write_temp(root, old).map_err(|_| error)?)),
            _ => None,
        };
        // A different editor need not honor the sibling lock. Recheck after
        // both syncs before publishing either the old or the new snapshot.
        if read_current()? != current {
            return Err(self.conflict);
        }
        if let Some((name, old)) = backup {
            old.persist(root.join(name)).map_err(|_| error)?;
        }
        if current.is_some() {
            pending.persist(path).map_err(|_| error)?;
        } else {
            pending.persist_noclobber(path).map_err(|_| error)?;
        }
        *revision = Some(blake3::hash(bytes));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROFILE: Profile = Profile {
        file: "prefs.json",
        backup: Some("prefs.json.bak"),
        lock: "prefs.lock",
        limit: 16,
        write_error: "write",
        conflict: "conflict",
        busy: "busy",
    };

    #[test]
    fn checks_external_edit_after_staging_both_files() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let mut revision = None;
        PROFILE.save(dir, &mut revision, b"first").unwrap();
        PROFILE.save(dir, &mut revision, b"second").unwrap();
        let result = PROFILE.save_using(dir, &mut revision, b"third", |root, bytes| {
            let staged = stage(root, bytes)?;
            if bytes == b"second" {
                fs::write(root.join(PROFILE.file), b"external")?;
            }
            Ok(staged)
        });
        assert_eq!(result, Err(PROFILE.conflict));
        assert_eq!(revision, Some(blake3::hash(b"second")));
        assert_eq!(fs::read(dir.join(PROFILE.file)).unwrap(), b"external");
        assert_eq!(
            fs::read(dir.join(PROFILE.backup.unwrap())).unwrap(),
            b"first"
        );
        assert_eq!(fs::read_dir(dir).unwrap().count(), 3);
    }

    #[test]
    fn identical_content_skips_staging_and_invalid_sizes_never_replace() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let mut revision = None;
        PROFILE.save(dir, &mut revision, b"first").unwrap();
        PROFILE
            .save_using(dir, &mut revision, b"first", |_, _| {
                panic!("unexpected staging")
            })
            .unwrap();
        assert!(PROFILE.save(dir, &mut revision, &[0; 17]).is_err());
        assert_eq!(fs::read(dir.join(PROFILE.file)).unwrap(), b"first");
        assert!(!dir.join(PROFILE.backup.unwrap()).exists());
    }
}
