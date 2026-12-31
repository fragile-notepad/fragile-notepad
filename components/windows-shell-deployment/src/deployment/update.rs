//! Reuse a signed package when possible. For a replacement, save the pending
//! signer before changing trust and commit only after registration succeeds.

use std::{fs, path::Path};
use windows::Win32::Foundation::CERT_E_EXPIRED;

use super::{InstallMode, registrations};
use crate::{
    PUBLISHER, Result, VERSION,
    files::{self, INPUTS, MSIX, STAGED, remove_file},
    now,
    packages::{self, Registration, Scope},
    signing,
    state::{self, Identity, State},
    trust,
};

// A change to the XML or logos requires a new four-part MSIX version.
// An editor or DLL update can reuse the signed package without creating a key.
fn same_package(installed: &str, requested: &str, same_inputs: bool) -> Result<bool> {
    fn version(text: &str) -> std::result::Result<Vec<u16>, std::num::ParseIntError> {
        text.split('.').map(str::parse).collect()
    }
    match version(requested)?.cmp(&version(installed)?) {
        std::cmp::Ordering::Less => Err("Cannot downgrade an installed Explorer identity".into()),
        std::cmp::Ordering::Equal if !same_inputs => {
            Err("Increment the MSIX version when changing package inputs".into())
        }
        std::cmp::Ordering::Equal => Ok(true),
        std::cmp::Ordering::Greater => Ok(false),
    }
}

pub(super) fn try_reuse(
    id: &Identity,
    path: &Path,
    mode: InstallMode,
    keep_registration: bool,
) -> Result<bool> {
    if !same_package(&id.version, VERSION, id.inputs == INPUTS)? {
        return Ok(false);
    }
    if !id.matches_file(path)? && !state::restore(path, id)? {
        return Ok(false);
    }

    let trusted = trust::contains(&id.public_certificate)?;
    let status = signing::signer_status(path, &id.public_certificate)?;
    if status == CERT_E_EXPIRED {
        // Expiry does not invalidate a registration Windows is already using.
        return Ok(trusted && keep_registration);
    }
    if trusted {
        status.ok()?;
        return Ok(true);
    }
    if mode != InstallMode::Enable {
        return Ok(false);
    }

    trust::add(&id.public_certificate)?;
    if let Err(error) = id.verify(path) {
        trust::remove(&id.public_certificate)?;
        return Err(error);
    }
    Ok(true)
}

pub(super) fn replace(
    state: &mut State,
    installed: Option<&Registration>,
    same_user: bool,
) -> Result<()> {
    if let Err(error) = install(state, installed, same_user) {
        let cleanup = if state.pending.is_some() {
            recover(state)
        } else {
            remove_file(&state.directory.join(STAGED))
        };
        if let Err(cleanup) = cleanup {
            return Err(format!("{error}. Explorer recovery failed. {cleanup}").into());
        }
        return Err(error);
    }
    Ok(())
}

fn install(state: &mut State, installed: Option<&Registration>, same_user: bool) -> Result<()> {
    // Remove a same-version registration first. Otherwise recovery could
    // mistake the old signer for the new one under the same package name.
    if let Some(old) = &state.active
        && let Some(entry) = installed
        && (old.version == VERSION || !same_user)
    {
        let scope = if same_user {
            Scope::CurrentUser
        } else {
            Scope::AllUsers
        };
        packages::remove(entry, scope)?;
    }

    let dir = &state.directory;
    let staged = dir.join(STAGED);
    state.pending = Some(sign(&staged)?);
    state.save()?;
    let next = state
        .pending
        .as_ref()
        .expect("just staged the signed package");
    trust::add(&next.public_certificate)?;
    next.verify(&staged)?;

    // First install needs the external files before registration. During
    // migration keep the old DLL until Windows accepts the new package.
    if state.active.is_none() {
        state.dll_sha256 = files::write_external(dir)?;
        state.save()?;
    }
    if same_user {
        packages::add(&staged, dir, &next.full_name)?;
    }
    if state.active.is_some() {
        state.dll_sha256 = files::write_external(dir)?;
    }
    commit(state, &staged)
}

fn sign(path: &Path) -> Result<Identity> {
    remove_file(path)?;
    let public = signing::sign_template(path)?;
    let (full_name, family) = packages::identity(path)?;
    Ok(Identity {
        full_name,
        family,
        version: VERSION.into(),
        publisher: PUBLISHER.into(),
        thumbprint: trust::thumbprint(&public)?,
        public_certificate: public,
        signed_sha256: trust::sha256(&fs::read(path)?)?,
        inputs: INPUTS.into(),
        installed_at_unix: now(),
    })
}

fn commit(state: &mut State, signed: &Path) -> Result<()> {
    let id = state.pending.as_ref().expect("committing a staged package");
    let path = state.directory.join(MSIX);
    if signed != path {
        fs::rename(signed, &path)?;
    }
    state.backup_package()?;
    if let Some(old) = &state.active {
        if old.full_name != id.full_name
            && packages::registrations(Scope::AllUsers)?
                .iter()
                .any(|entry| entry.full_name == old.full_name)
        {
            return Err("Other accounts still use the previous package".into());
        }
        trust::remove(&old.public_certificate)?;
    }
    state.active = state.pending.take();
    state.save()
}

pub(super) fn recover(state: &mut State) -> Result<()> {
    let Some(id) = &state.pending else {
        return Ok(());
    };
    let entries = registrations(state, Scope::AllUsers)?;
    if entries.iter().any(|entry| entry.full_name == id.full_name) {
        if !entries.iter().all(|r| r.healthy) {
            return Err("Windows has not finished registering the new identity".into());
        }
        if id.inputs != INPUTS {
            return Err("Finish interrupted setup with the installer that started it".into());
        }
        // A previous process signed the file. Check it again after the interruption.
        let staged = state.directory.join(STAGED);
        let signed = if staged.try_exists()? {
            staged
        } else {
            state.directory.join(MSIX)
        };
        id.verify(&signed)?;
        state.dll_sha256 = files::write_external(&state.directory)?;
        return commit(state, &signed);
    }
    trust::remove(&id.public_certificate)?;
    state.pending = None;
    if state.active.is_none() {
        return state.remove_component();
    }
    remove_file(&state.directory.join(STAGED))?;
    state.save()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_inputs_require_a_higher_package_version() {
        assert!(same_package("1.9.0.0", "1.9.0.0", true).unwrap());
        assert!(same_package("1.9.0.0", "1.9.0.0", false).is_err());
        assert!(!same_package("1.9.0.0", "1.10.0.0", false).unwrap());
        assert!(same_package("1.10.0.0", "1.9.0.0", false).is_err());
    }
}
