//! Require an installation path whose files only administrators can replace.

use std::{
    fs::{self, OpenOptions},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Component, Path, Prefix},
    ptr,
};

use windows::{
    Win32::{
        Foundation::{GENERIC_ALL, GENERIC_WRITE, HANDLE, HLOCAL},
        Security::{
            ACCESS_ALLOWED_ACE, ACE_HEADER,
            Authorization::{GetSecurityInfo, SE_FILE_OBJECT},
            DACL_SECURITY_INFORMATION, GetAce, GetSecurityDescriptorDacl,
            GetSecurityDescriptorOwner, INHERIT_ONLY_ACE, IsValidAcl, OWNER_SECURITY_INFORMATION,
            PSECURITY_DESCRIPTOR, PSID,
        },
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, DELETE, FILE_APPEND_DATA, FILE_ATTRIBUTE_DIRECTORY,
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_DELETE_CHILD, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_WRITE_ATTRIBUTES,
            FILE_WRITE_DATA, FILE_WRITE_EA, GetDriveTypeW, GetFileInformationByHandle,
            READ_CONTROL, WRITE_DAC, WRITE_OWNER,
        },
        System::{
            SystemServices::{
                ACCESS_ALLOWED_ACE_TYPE, ACCESS_ALLOWED_CALLBACK_ACE_TYPE, ACCESS_DENIED_ACE_TYPE,
            },
            WindowsProgramming::DRIVE_FIXED,
        },
    },
    core::{BOOL, HSTRING, Owned},
};

use crate::{Result, account::sid_text};

// Program Files is owned by TrustedInstaller. Elevated setup normally creates
// files owned by the Administrators group or LocalSystem.
const TRUSTED_INSTALLER: &str = "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";
const ADMINISTRATORS: &str = "S-1-5-32-544";
const SYSTEM: &str = "S-1-5-18";
const CREATOR_OWNER: &str = "S-1-3-0";

fn check_permissions(sd: PSECURITY_DESCRIPTOR, ancestor: bool) -> Result<()> {
    let mut owner = PSID::default();
    let mut acl = ptr::null_mut();
    let mut present = BOOL::default();
    let mut defaulted = BOOL::default();
    // The descriptor from Windows owns both the SID and the DACL for this call.
    unsafe {
        GetSecurityDescriptorOwner(sd, &mut owner, &mut defaulted)?;
        GetSecurityDescriptorDacl(sd, &mut present, &mut acl, &mut defaulted)?;
    }
    // Even without an explicit write grant, an owner can change the DACL.
    if !matches!(
        sid_text(owner)?.as_str(),
        SYSTEM | ADMINISTRATORS | TRUSTED_INSTALLER
    ) {
        return Err("The owner can grant write access outside the administrator group".into());
    }
    if !present.as_bool() || acl.is_null() || !unsafe { IsValidAcl(acl) }.as_bool() {
        return Err("Missing or invalid file permissions".into());
    }

    let mut unsafe_rights = DELETE.0
        | WRITE_DAC.0
        | WRITE_OWNER.0
        | FILE_DELETE_CHILD.0
        | FILE_WRITE_ATTRIBUTES.0
        | FILE_WRITE_EA.0
        | GENERIC_ALL.0
        | GENERIC_WRITE.0;
    // Windows lets users create sibling directories at the drive root. They
    // must not be able to replace existing children anywhere along our path.
    if !ancestor {
        unsafe_rights |= FILE_APPEND_DATA.0 | FILE_WRITE_DATA.0;
    }
    for index in 0..unsafe { (*acl).AceCount } {
        let mut raw = ptr::null_mut();
        unsafe { GetAce(acl, index.into(), &mut raw)? };
        let header = unsafe { &*raw.cast::<ACE_HEADER>() };
        let inherit_only = header.AceFlags as u32 & INHERIT_ONLY_ACE.0 != 0;
        if (ancestor && inherit_only) || header.AceType as u32 == ACCESS_DENIED_ACE_TYPE {
            continue;
        }
        // AppX adds conditional read access for WIN://SYSAPPID. Callback ACEs
        // share the allow ACE's mask and SID. Check the full grant regardless
        // of its condition and reject other unknown layouts.
        if !matches!(
            header.AceType as u32,
            ACCESS_ALLOWED_ACE_TYPE | ACCESS_ALLOWED_CALLBACK_ACE_TYPE
        ) {
            return Err("Unsupported access control entry".into());
        }
        // SidStart is the first DWORD of the inline SID.
        let grant = raw.cast::<ACCESS_ALLOWED_ACE>();
        if unsafe { (*grant).Mask } & unsafe_rights == 0 {
            continue;
        }
        let sid = PSID(unsafe { &raw mut (*grant).SidStart }.cast());
        match sid_text(sid)?.as_str() {
            SYSTEM | ADMINISTRATORS | TRUSTED_INSTALLER => (),
            CREATOR_OWNER if inherit_only => (),
            _ => return Err("Write or delete access granted to a non-administrator".into()),
        }
    }
    Ok(())
}

fn check_path(path: &Path, ancestor: bool) -> Result<()> {
    let file = OpenOptions::new()
        .access_mode(READ_CONTROL.0 | FILE_READ_ATTRIBUTES.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(path)?;
    let handle = HANDLE(file.as_raw_handle());
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(handle, &mut info)? };
    if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err("The installation path contains a reparse point".into());
    }
    if info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 == 0 && info.nNumberOfLinks != 1 {
        return Err("An installed file has another hard link".into());
    }

    let mut sd = PSECURITY_DESCRIPTOR::default();
    unsafe {
        GetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            None,
            None,
            None,
            None,
            Some(&mut sd),
        )
        .ok()?;
        let _storage = Owned::new(HLOCAL(sd.0));
        check_permissions(sd, ancestor)
    }
}

fn check_tree(dir: &Path) -> Result<()> {
    let mut parts = dir.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return Err("Expected an absolute installation path".into());
    };
    let (Prefix::Disk(drive) | Prefix::VerbatimDisk(drive)) = prefix.kind() else {
        return Err("The installation must be on a local drive".into());
    };
    if !dir.is_absolute() || parts.any(|p| p == Component::ParentDir) {
        return Err("Expected an absolute directory below a drive root".into());
    }
    let parents: Vec<_> = dir.ancestors().skip(1).collect();
    let root = parents.last().ok_or("Cannot install at the drive root")?;
    let resolved = fs::canonicalize(root)?;
    let mut resolved_parts = resolved.components();
    if unsafe { GetDriveTypeW(&HSTRING::from(root.as_os_str())) } != DRIVE_FIXED
        || !matches!(resolved_parts.next(), Some(Component::Prefix(p)) if p.kind() == Prefix::VerbatimDisk(drive))
        || resolved_parts.count() != 1
    {
        return Err("The installation requires a fixed, unredirected local drive".into());
    }
    for parent in parents.into_iter().rev() {
        check_path(parent, true)?;
    }
    check_path(dir, false)?;
    for entry in dir.read_dir()? {
        check_path(&entry?.path(), false)?;
    }
    let assets = dir.join("Assets");
    if assets.try_exists()? {
        for entry in assets.read_dir()? {
            check_path(&entry?.path(), false)?;
        }
    }
    Ok(())
}

/// Inspect the directory and its parents without changing their permissions.
pub(crate) fn check_install_dir(dir: &Path) -> std::result::Result<(), String> {
    check_tree(dir)
        .map_err(|error| format!("Cannot use this folder for the Explorer menu. {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };

    fn allowed(sddl: &str, ancestor: bool) -> bool {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                &HSTRING::from(sddl),
                SDDL_REVISION_1,
                &mut sd,
                None,
            )
            .unwrap();
            let _storage = Owned::new(HLOCAL(sd.0));
            check_permissions(sd, ancestor).is_ok()
        }
    }

    #[test]
    fn protected_directory_can_have_a_parent_permitting_siblings() {
        let root = format!("O:{TRUSTED_INSTALLER}D:(A;;0x4;;;AU)(A;OICIIO;GW;;;AU)");
        assert!(allowed(&root, true));
        assert!(!allowed(&root, false));
        assert!(allowed(
            "O:BAD:(A;OICI;FA;;;SY)(A;OICI;FRFX;;;BU)(A;OICIIO;GA;;;CO)",
            false
        ));
        assert!(!allowed("O:BAD:(A;;0x40;;;AU)", true));
    }

    #[test]
    fn external_package_can_read_but_cannot_modify_its_folder() {
        for (mask, expected) in [("0x1200a9", true), ("GW", false)] {
            let acl =
                format!(r#"O:BAD:(XA;OICI;{mask};;;BU;(WIN://SYSAPPID Contains "Example_123"))"#);
            assert_eq!(allowed(&acl, false), expected);
        }
    }

    #[test]
    fn untrusted_owner_or_write_grant_prevents_deployment() {
        for sddl in [
            "O:BUD:(A;;FR;;;BU)",
            "O:BA",
            "O:BAD:(A;;FA;;;WD)",
            "O:SYD:(A;OIIO;GW;;;BU)",
            "O:SYD:(A;;SD;;;AU)",
            "O:SYD:(A;;WD;;;S-1-5-21-1-2-3-1001)",
        ] {
            assert!(!allowed(sddl, false), "{sddl}");
        }
    }

    #[test]
    fn unsupported_paths_fail_before_accessing_the_destination() {
        for path in [
            r"\\server\share\app",
            r"C:\",
            r"C:\other\..\app",
            r"relative",
        ] {
            assert!(check_install_dir(Path::new(path)).is_err());
        }
    }
}
