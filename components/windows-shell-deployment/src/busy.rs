//! Detect processes using installed files without requesting shutdown.

use std::{
    fs::OpenOptions,
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Foundation::ERROR_MORE_DATA,
        Storage::FileSystem::{DELETE, FILE_FLAG_OPEN_REPARSE_POINT, FILE_WRITE_DATA},
        System::RestartManager::{
            CCH_RM_SESSION_KEY, RmEndSession, RmGetList, RmRegisterResources, RmStartSession,
        },
    },
    core::{HSTRING, PCWSTR, PWSTR},
};

use crate::files::{DLL_NAME, EDITOR};

fn in_use(files: &[PathBuf]) -> windows::core::Result<bool> {
    if files.is_empty() {
        return Ok(false);
    }
    let paths: Vec<_> = files
        .iter()
        .map(|file| HSTRING::from(file.as_os_str()))
        .collect();
    let names: Vec<_> = paths.iter().map(|file| PCWSTR(file.as_ptr())).collect();
    let mut session = 0;
    let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
    let (mut needed, mut count, mut reasons) = (0, 0, 0);
    unsafe {
        RmStartSession(&mut session, None, PWSTR(key.as_mut_ptr())).ok()?;
        let registered = RmRegisterResources(session, Some(&names), None, None).ok();
        let status =
            registered.map(|()| RmGetList(session, &mut needed, &mut count, None, &mut reasons));
        RmEndSession(session).ok()?;
        // An empty output buffer reports whether any processes would need to close.
        match status? {
            ERROR_MORE_DATA => Ok(true),
            code => code.ok().map(|()| needed != 0 || reasons != 0),
        }
    }
}

fn installed_files(dir: &Path, include_dll: bool) -> Result<Vec<PathBuf>, String> {
    let mut files = Vec::new();
    let names: &[&str] = if include_dll {
        &[EDITOR, DLL_NAME]
    } else {
        &[EDITOR]
    };
    for name in names {
        let path = dir.join(name);
        if path
            .try_exists()
            .map_err(|e| format!("Cannot check {name}. {e}"))?
        {
            files.push(path);
        }
    }
    Ok(files)
}

const BUSY_FILES: &str = "Installed files are in use. Save your work and close the editor. \
                          If the Explorer command is busy, sign out and retry.";

/// Removing a user registration can close running applications. A standard
/// user cannot fall back to opening the installed files for replacement.
pub(crate) fn check_user(dir: &Path) -> Result<(), String> {
    let files = installed_files(dir, true)?;
    if in_use(&files).map_err(|error| format!("Restart Manager failed. {error}"))? {
        return Err(BUSY_FILES.into());
    }
    Ok(())
}

/// Check only the files setup will replace. Missing files can be restored.
/// An exclusive open also catches locks that Restart Manager did not report.
pub(crate) fn check(dir: &Path, include_dll: bool) -> Result<(), String> {
    let files = installed_files(dir, include_dll)?;
    match in_use(&files) {
        Ok(true) => return Err(BUSY_FILES.into()),
        Ok(false) => (),
        Err(error) => eprintln!("Restart Manager failed. Checking file access directly. {error}"),
    }
    for path in files {
        // OPEN_EXISTING without truncation or deletion. A loaded DLL may be
        // mapped as an image even when the host has closed its file handle.
        if let Err(error) = OpenOptions::new()
            .access_mode(FILE_WRITE_DATA.0 | DELETE.0)
            .share_mode(0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(&path)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            let name = path.file_name().unwrap().to_string_lossy();
            return Err(format!("Cannot replace {name}. {error}"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_locked_dll_blocks_its_replacement_but_allows_editor_repair() {
        let dir = std::env::temp_dir().join(format!("fragile-lock-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join(DLL_NAME);
        fs::write(&path, b"unchanged").unwrap();
        let reader = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        let editor = check(&dir, false);
        let both = check(&dir, true);
        drop(reader);
        let released = check(&dir, true);
        let contents = fs::read(&path).unwrap();
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
        editor.unwrap();
        assert!(both.is_err());
        released.unwrap();
        assert_eq!(contents, b"unchanged");
    }
}
