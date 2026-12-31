//! Native paths used by the Explorer DLL and the installation tool for WinRT package operations.

use std::{
    ffi::OsString,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Component, Path, Prefix},
};

use ::windows::{
    Foundation::Uri,
    Win32::{
        Foundation::{E_INVALIDARG, E_UNEXPECTED, ERROR_FILENAME_EXCED_RANGE},
        UI::Shell::UrlCreateFromPathW,
    },
    core::{Error, HRESULT, HSTRING, PCWSTR, PWSTR, Result},
};

pub(crate) const MAX_NATIVE_PATH_UNITS: usize = 32_767;

// UrlCreateFromPathW accepts native UTF-16 but not verbatim path prefixes.
// Only strip prefixes with equivalent ordinary drive/UNC path semantics.
pub fn normal_path_units(path: &Path) -> Result<Vec<u16>> {
    let mut units: Vec<u16> = path.as_os_str().encode_wide().collect();
    if units.contains(&0) || !path.is_absolute() {
        return Err(Error::from_hresult(E_INVALIDARG));
    }
    let verbatim = units.starts_with(&[92, 92, 63, 92]);
    if verbatim {
        if units.contains(&(b'/' as u16)) {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        units.drain(..4);
        if units.len() >= 4
            && units[..3]
                .iter()
                .zip([85u16, 78, 67])
                .all(|(&unit, letter)| unit == letter || unit == letter + 32)
            && units[3] == 92
        {
            units.splice(..4, [92, 92]);
        }
    }
    let ordinary = OsString::from_wide(&units);
    let ordinary = Path::new(&ordinary);
    let unc = match ordinary.components().next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::Disk(_) => false,
            Prefix::UNC(_, _) => true,
            _ => return Err(Error::from_hresult(E_INVALIDARG)),
        },
        _ => return Err(Error::from_hresult(E_INVALIDARG)),
    };
    if !ordinary.is_absolute() {
        return Err(Error::from_hresult(E_INVALIDARG));
    }
    if verbatim {
        // Inspect raw components: Path::components can hide literal dot segments.
        // Ordinary Win32 parsing must not trim names, interpret separators, or
        // redirect verbatim files to DOS devices. A UNC host may end in a DNS dot.
        let tail = &units[if unc { 2 } else { 3 }..];
        let mut components = tail.split(|&unit| unit == b'\\' as u16).peekable();
        let mut index = 0;
        while let Some(component) = components.next() {
            let host = unc && index == 0;
            let filename = !unc || index >= 2;
            if (component.is_empty() && components.peek().is_some())
                || component.iter().any(|&unit| {
                    unit < 32 || matches!(unit, 34 | 42 | 47 | 58 | 60 | 62 | 63 | 124)
                })
                || component
                    .last()
                    .is_some_and(|&unit| unit == b' ' as u16 || (unit == b'.' as u16 && !host))
                || (filename && is_dos_device(component))
            {
                return Err(Error::from_hresult(E_INVALIDARG));
            }
            index += 1;
        }
    }
    if units.len() > MAX_NATIVE_PATH_UNITS {
        return Err(Error::from_hresult(HRESULT::from_win32(
            ERROR_FILENAME_EXCED_RANGE.0,
        )));
    }
    Ok(units)
}

fn is_dos_device(component: &[u16]) -> bool {
    let stem = component.split(|&unit| unit == b'.' as u16).next().unwrap();
    // Only classify reserved names; the original UTF-16 path stays unchanged.
    let Ok(stem) = String::from_utf16(stem) else {
        return false;
    };
    let stem = stem.trim_end_matches(' ').to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|suffix| {
            matches!(
                suffix,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
}

pub(crate) fn file_uri_string(path: &Path) -> Result<HSTRING> {
    let mut input = normal_path_units(path)?;
    // ASCII escaping needs at most three output units per input unit, plus
    // the file scheme and terminating NUL. Unicode stays in native UTF-16.
    let mut output = vec![0u16; input.len() * 3 + 16];
    let mut capacity = output.len() as u32;
    input.push(0);
    unsafe {
        UrlCreateFromPathW(
            PCWSTR(input.as_ptr()),
            PWSTR(output.as_mut_ptr()),
            &mut capacity,
            0,
        )?;
    }
    let length = output
        .iter()
        .position(|&unit| unit == 0)
        .ok_or_else(|| Error::from_hresult(E_UNEXPECTED))?;
    if length == 0 {
        return Err(Error::from_hresult(E_UNEXPECTED));
    }
    Ok(HSTRING::from_wide(&output[..length]))
}

pub fn file_uri(path: &Path) -> Result<Uri> {
    Uri::CreateUri(&file_uri_string(path)?)
}
