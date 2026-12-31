//! Setup owns the shared files. Package registration runs as the desktop user.

mod update;

use std::path::Path;

use crate::{
    Exit, Result, account, busy,
    files::{self, DLL_NAME, MSIX},
    log,
    packages::{self, Registration, Scope},
    state::{Identity, State},
    trust,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum InstallMode {
    /// The user explicitly agreed to create or restore certificate trust.
    Enable,
    /// Keep this user's command, asking NSIS for consent if trust must change.
    Maintain,
    /// Update the files used by other accounts without enrolling this user.
    Shared,
}

#[derive(PartialEq, Eq)]
pub enum UserAction {
    Register,
    Unregister,
    Verify,
}

pub fn selected(dir: &Path) -> Result<Exit> {
    let sid = account::interactive_sid()?;
    let selected = State::load(dir)?.users.contains(&sid)
        || packages::registrations(Scope::AllUsers)?
            .iter()
            .any(|entry| entry.external == dir && entry.users.contains(&sid));
    Ok(if selected {
        Exit::Success
    } else {
        Exit::NotSelected
    })
}

pub fn install(state: &mut State, mode: InstallMode) -> Result<Exit> {
    files::check_build(&state.directory)?;
    let sid = account::interactive_sid()?;
    let same_user = sid == account::current_sid()?;
    update::recover(state)?;

    let entries = registrations(state, Scope::AllUsers)?;
    let installed = entries.iter().find(|entry| entry.users.contains(&sid));
    let dir = &state.directory;
    let path = dir.join(MSIX);
    let needs_registration =
        mode != InstallMode::Shared && !installed.is_some_and(|entry| entry.healthy_at(dir));
    if mode != InstallMode::Shared && !state.users.contains(&sid) {
        state.users.push(sid.clone());
    }

    // Editor and DLL updates normally leave the signed MSIX and registration alone.
    let keep_registration = !needs_registration && !entries.is_empty();
    if let Some(id) = &state.active
        && update::try_reuse(id, &path, mode, keep_registration)?
    {
        state.dll_sha256 = files::write_external(dir)?;
        if needs_registration && same_user {
            register(dir, id, installed)?;
        }
        state.backup_package()?;
        state.save()?;
        return Ok(if needs_registration && !same_user {
            Exit::RegisterAsUser
        } else {
            Exit::Success
        });
    }

    match mode {
        InstallMode::Maintain => return Ok(Exit::NeedConsent),
        InstallMode::Shared => {
            return Err(
                "An existing user must run setup to migrate the shared Explorer command".into(),
            );
        }
        InstallMode::Enable => {}
    }
    if entries
        .iter()
        .flat_map(|entry| &entry.users)
        .any(|user| *user != sid)
    {
        return Err("Other accounts still use the previous Explorer package".into());
    }
    if state.active.is_none() && (path.try_exists()? || dir.join(DLL_NAME).try_exists()?) {
        return Err("The installation already contains unowned Explorer files".into());
    }
    update::replace(state, installed, same_user)?;
    Ok(if same_user {
        Exit::Success
    } else {
        Exit::RegisterAsUser
    })
}

pub fn remove(state: &mut State, scope: Scope) -> Result<Exit> {
    if state.is_empty() {
        return Ok(Exit::Success);
    }
    let entries = registrations(state, Scope::AllUsers)?;
    match scope {
        Scope::AllUsers => {
            for entry in &entries {
                packages::remove(entry, Scope::AllUsers)?;
            }
        }
        Scope::CurrentUser => {
            let sid = account::interactive_sid()?;
            let same_user = sid == account::current_sid()?;
            state.users.retain(|user| *user != sid);
            for entry in entries.iter().filter(|entry| entry.users.contains(&sid)) {
                // An alternate administrator cannot unregister just the desktop
                // user. Let the original NSIS process do it if the package is shared.
                if !same_user && entry.users.len() > 1 {
                    state.save()?;
                    return Ok(Exit::RemoveAsUser);
                }
                let scope = if same_user {
                    Scope::CurrentUser
                } else {
                    Scope::AllUsers
                };
                packages::remove(entry, scope)?;
            }
        }
    }

    // Query Windows again before removing shared files and trust.
    if !packages::registrations(Scope::AllUsers)?.is_empty() {
        if scope == Scope::AllUsers {
            return Err("Windows still reports users of this package".into());
        }
        state.save()?;
        return Ok(Exit::OtherUsers);
    }
    for id in state.identities() {
        trust::remove(&id.public_certificate)?;
    }
    state.remove_component()?;
    Ok(Exit::Success)
}

/// Run from the original desktop process after an alternate account approved UAC.
pub fn user(state: &State, action: UserAction) -> Result<Exit> {
    let dir = &state.directory;
    let id = state
        .active
        .as_ref()
        .ok_or("Explorer setup is incomplete")?;
    let entries = registrations(state, Scope::CurrentUser)?;
    let installed = entries.iter().find(|entry| entry.full_name == id.full_name);

    if action == UserAction::Unregister {
        if let Some(entry) = installed {
            if let Err(error) = busy::check_user(dir) {
                log(&error);
                return Ok(Exit::Busy);
            }
            packages::remove(entry, Scope::CurrentUser)?;
        }
        return Ok(Exit::Success);
    }

    id.verify(&dir.join(MSIX))?;
    files::check_installed(dir, &state.dll_sha256)?;
    if !installed.is_some_and(|entry| entry.healthy_at(dir)) {
        if action == UserAction::Verify {
            return Err("This account has no healthy Explorer registration".into());
        }
        register(dir, id, installed)?;
    }
    Ok(Exit::Success)
}

fn registrations(state: &State, scope: Scope) -> Result<Vec<Registration>> {
    let entries = packages::registrations(scope)?;
    let msix = state.directory.join(MSIX);
    for entry in &entries {
        let id = state
            .identities()
            .find(|id| id.full_name == entry.full_name)
            .ok_or("Another package uses this name")?;
        // When the location changed, match the signed copy Windows kept.
        if entry.external != state.directory
            && (!id.matches_file(&msix)? || !entry.same_signature(&msix)?)
        {
            return Err("Another installation owns this Explorer registration".into());
        }
    }
    Ok(entries)
}

fn register(dir: &Path, id: &Identity, installed: Option<&Registration>) -> Result<()> {
    // AppX rejects an in-place change of external location (0x80073D0B).
    if let Some(entry) = installed.filter(|entry| entry.external != dir) {
        packages::remove(entry, Scope::CurrentUser)?;
    }
    packages::add(&dir.join(MSIX), dir, &id.full_name)
}
