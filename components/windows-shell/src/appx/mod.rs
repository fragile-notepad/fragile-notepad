//! WinRT package calls shared by standalone registration and the installer.
//! Callers enter the MTA on their own thread and notify Explorer after success.

use ::windows::{
    Management::Deployment::{AddPackageOptions, DeploymentResult, PackageManager},
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    core::{Error, Result},
};
use std::path::Path;

pub(crate) mod native_path;

pub(crate) struct Apartment;

impl Apartment {
    pub(crate) fn enter() -> Result<Self> {
        unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
        Ok(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() };
    }
}

pub(crate) fn check(result: DeploymentResult) -> Result<()> {
    let code = result.ExtendedErrorCode()?;
    if code.is_err() {
        let activity = result.ActivityId().unwrap_or_default();
        let text = result.ErrorText().unwrap_or_default();
        return Err(Error::new(
            code,
            format!("AppX deployment {activity:?} {}", text.display()),
        ));
    }
    Ok(())
}

/// Deploy a verified local package for the calling user without forcing app shutdown.
pub(crate) fn add(msix: &Path, external: &Path) -> Result<()> {
    let options = AddPackageOptions::new()?;
    options.SetExternalLocationUri(&native_path::file_uri(external)?)?;
    check(
        PackageManager::new()?
            .AddPackageByUriAsync(&native_path::file_uri(msix)?, &options)?
            .join()?,
    )
}
