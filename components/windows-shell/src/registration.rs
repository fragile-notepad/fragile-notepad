//! Explorer registration for standalone use and the Windows installer.
#![allow(non_snake_case)]

use std::{ffi::OsStr, os::windows::ffi::OsStrExt, path::Path};

use ::windows::{
    Win32::{
        Foundation::{E_INVALIDARG, ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_PATH_NOT_FOUND},
        System::Registry::{
            HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_ALL_ACCESS, KEY_WOW64_32KEY,
            KEY_WOW64_64KEY, REG_OPTION_NON_VOLATILE, REG_SAM_FLAGS, REG_SZ, RRF_RT_REG_SZ,
            RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegGetValueW, RegSetValueExW,
        },
        UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify},
    },
    core::{BOOL, Error, HRESULT, PCWSTR, Result},
};

use crate::{
    modern,
    os_version::{MenuGeneration, current_menu_generation},
    windows::{COMMAND_CLSID, TITLE, module_path},
};

const VERB_KEY: &str = r"*\shell\FragileNotepad.Edit";

// The registration host and DLL must match Explorer's architecture.
const REGISTRY_VIEW: REG_SAM_FLAGS = if cfg!(target_pointer_width = "64") {
    KEY_WOW64_64KEY
} else {
    KEY_WOW64_32KEY
};

struct Key(HKEY);

impl Key {
    fn create(parent: HKEY, name: &str) -> Result<Self> {
        let name = wide(OsStr::new(name))?;
        let mut key = HKEY::default();
        unsafe {
            RegCreateKeyExW(
                parent,
                PCWSTR(name.as_ptr()),
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_ALL_ACCESS | REGISTRY_VIEW,
                None,
                &mut key,
                None,
            )
            .ok()?;
        }
        Ok(Self(key))
    }

    fn set(&self, name: &str, value: &OsStr) -> Result<()> {
        let name = wide(OsStr::new(name))?;
        let bytes: Vec<u8> = wide(value)?
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect();
        unsafe { RegSetValueExW(self.0, PCWSTR(name.as_ptr()), None, REG_SZ, Some(&bytes)).ok() }
    }

    fn matches(&self, subkey: &str, name: &str, expected: &OsStr) -> Result<bool> {
        let subkey = wide(OsStr::new(subkey))?;
        let name = wide(OsStr::new(name))?;
        let expected = wide(expected)?;
        let mut value = vec![0u16; expected.len()];
        let mut bytes = size_of_val(value.as_slice()) as u32;
        let status = unsafe {
            RegGetValueW(
                self.0,
                PCWSTR(subkey.as_ptr()),
                PCWSTR(name.as_ptr()),
                RRF_RT_REG_SZ,
                None,
                Some(value.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
        };
        if matches!(
            status,
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND | ERROR_MORE_DATA
        ) {
            return Ok(false);
        }
        status.ok()?;
        Ok(bytes as usize == size_of_val(value.as_slice()) && value == expected)
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

fn wide(value: &OsStr) -> Result<Vec<u16>> {
    let mut units: Vec<u16> = value.encode_wide().collect();
    if units.contains(&0) {
        return Err(Error::from_hresult(E_INVALIDARG));
    }
    units.push(0);
    Ok(units)
}

fn class_key() -> String {
    format!("CLSID\\{{{COMMAND_CLSID:?}}}")
}

fn register_at(classes: &Key, dll: &Path) -> Result<()> {
    if !dll.is_absolute() {
        return Err(Error::from_hresult(E_INVALIDARG));
    }
    let executable = dll
        .parent()
        .ok_or_else(|| Error::from_hresult(E_INVALIDARG))?
        .join("fragile-notepad.exe");
    // Validate native strings before writing any registration values.
    wide(dll.as_os_str())?;
    wide(executable.as_os_str())?;
    let server = Key::create(classes.0, &format!("{}\\InprocServer32", class_key()))?;
    server.set("", dll.as_os_str())?;
    server.set("ThreadingModel", OsStr::new("Apartment"))?;
    let verb = Key::create(classes.0, VERB_KEY)?;
    verb.set("MUIVerb", OsStr::new(TITLE))?;
    let mut icon = OsStr::new("\"").to_os_string();
    icon.push(executable);
    icon.push("\",0");
    verb.set("Icon", &icon)?;
    verb.set(
        "ExplorerCommandHandler",
        OsStr::new(&format!("{{{COMMAND_CLSID:?}}}")),
    )?;
    verb.set("MultiSelectModel", OsStr::new("Player"))?;
    verb.set("NeverDefault", OsStr::new(""))
}

fn unregister_at(classes: &Key, dll: &Path) -> Result<()> {
    // Another copy may have taken over this CLSID since installation.
    let class = class_key();
    if !classes.matches(&format!("{class}\\InprocServer32"), "", dll.as_os_str())? {
        return Ok(());
    }
    let handler = format!("{{{COMMAND_CLSID:?}}}");
    if classes.matches(VERB_KEY, "ExplorerCommandHandler", OsStr::new(&handler))? {
        remove_tree(classes.0, VERB_KEY)?;
    }
    remove_tree(classes.0, &class)
}

fn register_for(
    generation: MenuGeneration,
    classes: &Key,
    dll: &Path,
    register_modern: impl FnOnce() -> Result<()>,
) -> Result<()> {
    match generation {
        MenuGeneration::Legacy => register_at(classes, dll),
        MenuGeneration::Modern => {
            register_modern()?;
            // A successful modern registration replaces the old classic verb.
            // Keep it intact if package deployment fails, and never silently
            // install a classic fallback on Windows 11.
            unregister_at(classes, dll)
        }
    }
}

fn unregister_for(
    generation: MenuGeneration,
    classes: &Key,
    dll: &Path,
    unregister_modern: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let modern = match generation {
        MenuGeneration::Legacy => Ok(()),
        MenuGeneration::Modern => unregister_modern(),
    };
    // Also clean up the component's old registry keys after an OS upgrade or
    // an earlier classic installation, even if modern removal reports an error.
    let legacy = unregister_at(classes, dll);
    modern.and(legacy)
}

fn remove_tree(parent: HKEY, name: &str) -> Result<()> {
    let name = wide(OsStr::new(name))?;
    let status = unsafe { RegDeleteTreeW(parent, PCWSTR(name.as_ptr())) };
    if status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND {
        Ok(())
    } else {
        status.ok()
    }
}

fn change_menu(root: HKEY, menu: MenuGeneration, install: bool) -> Result<()> {
    let dll = module_path()?;
    let classes = Key::create(root, r"Software\Classes")?;
    if install {
        register_for(menu, &classes, &dll, || modern::register(&dll))?;
    } else {
        unregister_for(menu, &classes, &dll, || modern::unregister(&dll))?;
    }
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
    Ok(())
}

/// Standalone registration uses the current user's native menu.
#[unsafe(no_mangle)]
pub extern "system" fn DllRegisterServer() -> HRESULT {
    current_menu_generation()
        .and_then(|menu| change_menu(HKEY_CURRENT_USER, menu, true))
        .into()
}

#[unsafe(no_mangle)]
pub extern "system" fn DllUnregisterServer() -> HRESULT {
    current_menu_generation()
        .and_then(|menu| change_menu(HKEY_CURRENT_USER, menu, false))
        .into()
}

fn classic_root(name: &str) -> Result<HKEY> {
    match name {
        "classic-user" => Ok(HKEY_CURRENT_USER),
        "classic-machine" => Ok(HKEY_LOCAL_MACHINE),
        _ => Err(Error::from_hresult(E_INVALIDARG)),
    }
}

/// Setup uses regsvr32 /n /i for the classic menu only. The deployment
/// tool handles the Windows 11 package for the original desktop user.
///
/// # Safety
/// A non-null command must point to a terminated UTF-16 string.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllInstall(install: BOOL, command: PCWSTR) -> HRESULT {
    if command.is_null() {
        return E_INVALIDARG;
    }
    let Ok(name) = (unsafe { command.to_string() }) else {
        return E_INVALIDARG;
    };
    classic_root(&name)
        .and_then(|root| change_menu(root, MenuGeneration::Legacy, install.as_bool()))
        .into()
}

#[cfg(test)]
mod tests;
