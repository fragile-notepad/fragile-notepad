//! Keep a machine copy of the last committed and in-progress identities so
//! setup can recover even if the entire application directory was deleted.

use crate::{
    Result,
    files::{self, LOCK, MSIX, STATE_FILE, remove_file, replace},
    packages, signing, trust,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND},
        System::Registry::*,
    },
    core::{Owned, PCWSTR, w},
};

// The existing NSIS installer stores its machine entry in the 32-bit view.
const SETUP: PCWSTR = w!("Software\\Fragile Notepad authors\\Fragile Notepad");
const VALUE: PCWSTR = w!("ExplorerIdentity");
const BACKUP: PCWSTR = w!("ExplorerRepairPackage");

#[derive(Serialize, Deserialize)]
pub struct Identity {
    pub full_name: String,
    pub family: String,
    pub version: String,
    pub publisher: String,
    pub thumbprint: String,
    pub public_certificate: Vec<u8>,
    pub signed_sha256: String,
    pub inputs: String,
    pub installed_at_unix: u64,
}

#[derive(Default, Serialize, Deserialize)]
pub struct State {
    #[serde(default)]
    pub dll_sha256: String,
    pub directory: PathBuf,
    pub active: Option<Identity>,
    pub pending: Option<Identity>,
    pub users: Vec<String>,
}

pub fn lock(dir: &Path) -> std::io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::FILE_FLAG_DELETE_ON_CLOSE;

    fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .share_mode(0)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE.0)
        .open(dir.join(LOCK))
}

fn setup_key(write: bool) -> Result<Owned<HKEY>> {
    let mut key = Owned::<HKEY>::default();
    let rights = if write {
        KEY_SET_VALUE
    } else {
        KEY_QUERY_VALUE
    };
    unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            SETUP,
            None,
            rights | KEY_WOW64_32KEY,
            &mut *key,
        )
        .ok()?;
    }
    Ok(key)
}

pub fn install_dir() -> Result<PathBuf> {
    let key = setup_key(false)?;
    let mut buffer = [0u16; 32768];
    let mut bytes = size_of_val(&buffer) as u32;
    unsafe {
        RegGetValueW(
            *key,
            PCWSTR::null(),
            PCWSTR::null(),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
        .ok()?;
    }
    Ok(PathBuf::from(String::from_utf16(
        &buffer[..(bytes as usize / 2).saturating_sub(1)],
    )?))
}

fn read_machine(value: PCWSTR) -> Result<Option<Vec<u8>>> {
    let key = setup_key(false)?;
    let mut size = 0;
    unsafe {
        let rc = RegGetValueW(
            *key,
            PCWSTR::null(),
            value,
            RRF_RT_REG_BINARY,
            None,
            None,
            Some(&mut size),
        );
        if matches!(rc, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) {
            return Ok(None);
        }
        rc.ok()?;
        let mut bytes = vec![0; size as usize];
        RegGetValueW(
            *key,
            PCWSTR::null(),
            value,
            RRF_RT_REG_BINARY,
            None,
            Some(bytes.as_mut_ptr().cast()),
            Some(&mut size),
        )
        .ok()?;
        bytes.truncate(size as usize);
        Ok(Some(bytes))
    }
}

impl Identity {
    pub fn verify(&self, path: &Path) -> Result<()> {
        if !self.matches_file(path)?
            || !trust::contains(&self.public_certificate)?
            || signing::verify(path)? != self.public_certificate
        {
            return Err("The signed identity, signer or package contents have changed".into());
        }
        Ok(())
    }

    pub fn matches_file(&self, path: &Path) -> Result<bool> {
        Ok(path.try_exists()? && trust::sha256(&fs::read(path)?)? == self.signed_sha256)
    }
}

impl State {
    pub fn is_empty(&self) -> bool {
        self.active.is_none() && self.pending.is_none()
    }

    pub fn identities(&self) -> impl Iterator<Item = &Identity> {
        self.active.iter().chain(&self.pending)
    }

    pub fn check_destination(dir: &Path) -> Result<()> {
        if install_dir().is_ok_and(|current| current == dir) && !Self::load(dir)?.is_empty() {
            return Ok(());
        }
        files::check_new_install(dir)
    }

    pub fn load(dir: &Path) -> Result<Self> {
        // A single registry value is atomic. A power loss between writes can
        // leave the readable file behind the registry by one operation.
        let file = dir.join(STATE_FILE);
        let (bytes, from_file) = match read_machine(VALUE)? {
            Some(bytes) => (bytes, false),
            None if file.try_exists()? => (fs::read(file)?, true),
            None => {
                return Ok(Self {
                    directory: dir.into(),
                    ..Default::default()
                });
            }
        };
        let state: Self = serde_json::from_slice(&bytes)?;
        if state.directory != dir {
            return Err("Shell ownership belongs to a different installation directory".into());
        }
        if from_file {
            state.check_file_copy()?;
        }
        Ok(state)
    }

    // If the machine value is missing, match the file copy to the signed MSIX.
    // Repair and removal must also work after trust was deleted or expired.
    fn check_file_copy(&self) -> Result<()> {
        let package = self.active.as_ref().ok_or("Missing installed identity")?;
        let path = self.directory.join(MSIX);
        if self.pending.is_some()
            || !package.matches_file(&path)?
            || packages::identity(&path)?.0 != package.full_name
        {
            return Err("Cannot confirm ownership from the remaining Explorer files".into());
        }
        let _trust_status = signing::signer_status(&path, &package.public_certificate)?;
        Ok(())
    }

    pub fn save(&self) -> Result<()> {
        let key = setup_key(true)?;
        let bytes = serde_json::to_vec(self)?;
        unsafe {
            RegSetValueExW(*key, VALUE, None, REG_BINARY, Some(&bytes)).ok()?;
            RegFlushKey(*key).ok()?;
        }
        replace(&self.directory.join(STATE_FILE), &bytes)
    }

    pub fn remove_component(&self) -> Result<()> {
        files::remove_component(&self.directory)?;
        remove_file(&self.directory.join(STATE_FILE))?;
        let key = setup_key(true)?;
        for value in [BACKUP, VALUE] {
            let rc = unsafe { RegDeleteValueW(*key, value) };
            if rc != ERROR_FILE_NOT_FOUND {
                rc.ok()?;
            }
        }
        Ok(())
    }

    // Keep a copy even if the entire installation folder is lost.
    pub fn backup_package(&self) -> Result<()> {
        let bytes = fs::read(self.directory.join(MSIX))?;
        if read_machine(BACKUP)?.as_deref() != Some(&bytes) {
            let key = setup_key(true)?;
            unsafe {
                RegSetValueExW(*key, BACKUP, None, REG_BINARY, Some(&bytes)).ok()?;
            }
        }
        Ok(())
    }
}

pub fn restore(path: &Path, identity: &Identity) -> Result<bool> {
    if let Some(bytes) = read_machine(BACKUP)?
        && trust::sha256(&bytes)? == identity.signed_sha256
    {
        replace(path, &bytes)?;
        return Ok(true);
    }
    Ok(false)
}
