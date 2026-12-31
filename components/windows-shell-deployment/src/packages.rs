//! Query Windows for registrations before changing the shared installation.
//! PackageManager adds packages for the calling user, even after UAC elevation.

use std::path::{Path, PathBuf};

use windows::{
    ApplicationModel::Package,
    Management::Deployment::{PackageInstallState, PackageManager, RemovalOptions},
    Win32::{
        Foundation::{E_ACCESSDENIED, ERROR_BUSY},
        Storage::Packaging::Appx::{
            APPX_FOOTPRINT_FILE_TYPE_SIGNATURE, AppxFactory, IAppxFactory, IAppxPackageReader,
        },
        System::Com::{
            CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, STGM_READ, STGM_SHARE_DENY_WRITE,
        },
        UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify, SHCreateStreamOnFileEx},
    },
    core::{Error, HRESULT, HSTRING, PWSTR, Result},
};

use crate::{
    PACKAGE_NAME, PUBLISHER, account,
    appx::{self, Apartment},
};

fn notify_explorer() {
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

fn reader(path: &Path) -> Result<IAppxPackageReader> {
    unsafe {
        let source = SHCreateStreamOnFileEx(
            &HSTRING::from(path.as_os_str()),
            (STGM_READ | STGM_SHARE_DENY_WRITE).0,
            0,
            false,
            None,
        )?;
        let factory: IAppxFactory = CoCreateInstance(&AppxFactory, None, CLSCTX_INPROC_SERVER)?;
        factory.CreatePackageReader(&source)
    }
}

/// Ask Windows for the full name and family that this MSIX would register.
pub(crate) fn identity(path: &Path) -> Result<(String, String)> {
    unsafe fn take_string(value: PWSTR) -> Result<String> {
        let text = unsafe { value.to_string() };
        unsafe { CoTaskMemFree(Some(value.0.cast())) };
        Ok(text?)
    }
    let _apartment = Apartment::enter()?;
    unsafe {
        let id = reader(path)?.GetManifest()?.GetPackageId()?;
        if take_string(id.GetName()?)? != PACKAGE_NAME
            || !id.ComparePublisher(&HSTRING::from(PUBLISHER))?.as_bool()
        {
            return Err(Error::new(
                E_ACCESSDENIED,
                "Unexpected package name or publisher",
            ));
        }
        Ok((
            take_string(id.GetPackageFullName()?)?,
            take_string(id.GetPackageFamilyName()?)?,
        ))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
    CurrentUser,
    AllUsers,
}

#[derive(Debug)]
pub(crate) struct Registration {
    pub full_name: String,
    installed: PathBuf,
    pub external: PathBuf,
    pub users: Vec<String>,
    pub healthy: bool,
}

impl Registration {
    pub fn healthy_at(&self, dir: &Path) -> bool {
        self.healthy && self.external == dir
    }

    // Windows keeps this signature in WindowsApps even when the external
    // directory moves. Only rebind the exact package signed by this setup.
    pub fn same_signature(&self, msix: &Path) -> crate::Result<bool> {
        let _apartment = Apartment::enter()?;
        let installed = std::fs::read(self.installed.join("AppxSignature.p7x"))?;
        unsafe {
            let file = reader(msix)?.GetFootprintFile(APPX_FOOTPRINT_FILE_TYPE_SIGNATURE)?;
            let mut signature = vec![0u8; file.GetSize()? as usize];
            let mut read = 0;
            file.GetStream()?
                .Read(
                    signature.as_mut_ptr().cast(),
                    signature.len().try_into()?,
                    Some(&mut read),
                )
                .ok()?;
            Ok(read as usize == signature.len() && signature == installed)
        }
    }
}

fn external_path(package: &Package) -> Result<PathBuf> {
    Ok(PathBuf::from(
        package.EffectiveExternalPath()?.to_os_string(),
    ))
}

fn registration(package: &Package, user: String) -> Result<Registration> {
    let id = package.Id()?;
    Ok(Registration {
        full_name: id.FullName()?.to_string(),
        installed: PathBuf::from(package.InstalledPath()?.to_os_string()),
        external: external_path(package)?,
        users: vec![user],
        healthy: package.Status()?.VerifyIsOK()?,
    })
}

fn conflict() -> Error {
    Error::new(
        E_ACCESSDENIED,
        "The package is registered to a different installation",
    )
}

fn busy() -> Error {
    Error::new(
        HRESULT::from_win32(ERROR_BUSY.0),
        "Package deployment is pending",
    )
}

fn installed_users(manager: &PackageManager, full_name: &HSTRING) -> Result<Option<Registration>> {
    let users = manager.FindUsers(full_name)?.First()?;
    let mut entry: Option<Registration> = None;
    while users.HasCurrent()? {
        let user = users.Current()?;
        match user.InstallState()? {
            PackageInstallState::NotInstalled | PackageInstallState::Staged => {}
            PackageInstallState::Installed => {
                // A user's external path can override the machine path.
                let sid = user.UserSecurityId()?;
                let installed =
                    manager.FindPackageByUserSecurityIdPackageFullName(&sid, full_name)?;
                if let Some(item) = &mut entry {
                    if item.external != external_path(&installed)? {
                        return Err(conflict());
                    }
                    item.healthy &= installed.Status()?.VerifyIsOK()?;
                    item.users.push(sid.to_string());
                } else {
                    entry = Some(registration(&installed, sid.to_string())?);
                }
            }
            _ => return Err(busy()),
        }
        users.MoveNext()?;
    }
    Ok(entry)
}

/// AllUsers requires elevation and returns the users of each installed version.
pub(crate) fn registrations(scope: Scope) -> Result<Vec<Registration>> {
    let _apartment = Apartment::enter()?;
    let manager = PackageManager::new()?;
    let name = HSTRING::from(PACKAGE_NAME);
    let publisher = HSTRING::from(PUBLISHER);
    let packages = if scope == Scope::AllUsers {
        manager.FindPackagesByNamePublisher(&name, &publisher)?
    } else {
        manager.FindPackagesByUserSecurityIdNamePublisher(&HSTRING::new(), &name, &publisher)?
    };
    let mut found = Vec::new();
    // Use fallible iterators throughout. A partial enumeration must never be
    // interpreted as permission to delete shared files or certificate trust.
    let iter = packages.First()?;
    while iter.HasCurrent()? {
        let package = iter.Current()?;
        if scope == Scope::AllUsers {
            found.extend(installed_users(&manager, &package.Id()?.FullName()?)?);
        } else {
            found.push(registration(&package, account::current_sid()?)?);
        }
        iter.MoveNext()?;
    }
    Ok(found)
}

pub(crate) fn add(msix: &Path, external: &Path, full_name: &str) -> crate::Result<()> {
    let _apartment = Apartment::enter()?;
    appx::add(msix, external)?;
    notify_explorer();
    let entries = registrations(Scope::CurrentUser)?;
    if !entries
        .iter()
        .any(|entry| entry.full_name == full_name && entry.healthy_at(external))
    {
        return Err("Windows did not register the expected external package for this user".into());
    }
    Ok(())
}

/// The caller has already matched this registration and checked busy files.
pub(crate) fn remove(package: &Registration, scope: Scope) -> Result<()> {
    let _apartment = Apartment::enter()?;
    let manager = PackageManager::new()?;
    // Build 26100.1742 exposes DeferRemovalWhenPackagesAreInUse but
    // rejects it with E_INVALIDARG. All callers check for file users first.
    let options = match scope {
        Scope::CurrentUser => RemovalOptions::None,
        Scope::AllUsers => RemovalOptions::RemoveForAllUsers,
    };
    appx::check(
        manager
            .RemovePackageWithOptionsAsync(&HSTRING::from(&package.full_name), options)?
            .join()?,
    )?;
    notify_explorer();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_reads_the_built_x64_identity() -> Result<()> {
        let template = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/windows-shell")
            .join(format!("{PACKAGE_NAME}.unsigned.msix"));
        let (full_name, family) = identity(&template)?;
        let publisher_id = family.strip_prefix(&format!("{PACKAGE_NAME}_")).unwrap();
        let version = env!("PACKAGE_VERSION");
        assert_eq!(
            full_name,
            format!("{PACKAGE_NAME}_{version}_x64__{publisher_id}")
        );
        Ok(())
    }
}
