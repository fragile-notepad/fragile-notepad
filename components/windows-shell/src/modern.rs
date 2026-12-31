//! Explicit current-user deployment for the Windows 11 context menu.
//! Package registration is installer work and never runs in Explorer callbacks.

use std::{io, path::Path, thread};

use ::windows::{
    Management::Deployment::PackageManager,
    Win32::Foundation::{E_INVALIDARG, E_UNEXPECTED, ERROR_FILE_NOT_FOUND, ERROR_GEN_FAILURE},
    core::{Error, HRESULT, HSTRING, Result},
};

use crate::appx::{self, native_path::normal_path_units};

const PACKAGE_NAME: &str = env!("FRAGILE_SHELL_PACKAGE_NAME");
const PACKAGE_PUBLISHER: &str = env!("FRAGILE_SHELL_PUBLISHER");
const PACKAGE_FILE: &str = concat!(env!("FRAGILE_SHELL_PACKAGE_NAME"), ".msix");

fn io_error(error: io::Error, context: &str) -> Error {
    let code = error.raw_os_error().unwrap_or(ERROR_GEN_FAILURE.0 as i32);
    Error::new(
        HRESULT::from_win32(code as u32),
        format!("{context}: {error}"),
    )
}

// WinRT asynchronous deployment uses a blocking completion wait. A fresh MTA
// avoids depending on a registration host's STA or its message pump.
fn on_mta(action: impl FnOnce() -> Result<()> + Send + 'static) -> Result<()> {
    thread::Builder::new()
        .name("fragile-shell-deployment".into())
        .spawn(move || {
            let _apartment = appx::Apartment::enter()?;
            action()
        })
        .map_err(|error| io_error(error, "Could not start shell package deployment"))?
        .join()
        .map_err(|_| Error::new(E_UNEXPECTED, "Shell package deployment worker panicked"))?
}

pub(crate) fn register(dll: &Path) -> Result<()> {
    // Validate paths and the required signed package before starting WinRT or
    // making any system changes. Package signing/trust belongs to packaging.
    normal_path_units(dll)?;
    let external = dll
        .parent()
        .ok_or_else(|| Error::from_hresult(E_INVALIDARG))?
        .to_path_buf();
    let package = external.join(PACKAGE_FILE);
    let metadata = package.metadata().map_err(|error| {
        io_error(
            error,
            "Windows 11 shell registration requires the adjacent signed FragileNotepad.ShellIntegration.msix",
        )
    })?;
    if !metadata.is_file() {
        return Err(Error::new(
            HRESULT::from_win32(ERROR_FILE_NOT_FOUND.0),
            "The adjacent shell identity package is not a file",
        ));
    }
    on_mta(move || appx::add(&package, &external))
}

pub(crate) fn unregister(dll: &Path) -> Result<()> {
    let external = dll
        .parent()
        .ok_or_else(|| Error::from_hresult(E_INVALIDARG))?
        .to_path_buf();
    on_mta(move || {
        let manager = PackageManager::new()?;
        // The empty SID selects the calling user. Another installation can
        // have the same package name and publisher at a different location.
        let packages = manager.FindPackagesByUserSecurityIdNamePublisher(
            &HSTRING::new(),
            &HSTRING::from(PACKAGE_NAME),
            &HSTRING::from(PACKAGE_PUBLISHER),
        )?;
        let iterator = packages.First()?;
        let mut names = Vec::new();
        while iterator.HasCurrent()? {
            let package = iterator.Current()?;
            if Path::new(&package.EffectiveExternalPath()?.to_os_string()) == external {
                names.push(package.Id()?.FullName()?);
            }
            iterator.MoveNext()?;
        }
        // Snapshot before removal: mutating the deployment set must not affect
        // enumeration, and all enumeration errors must reach the caller.
        for name in names {
            appx::check(manager.RemovePackageAsync(&name)?.join()?)?;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::windows::Win32::{Foundation::ERROR_PATH_NOT_FOUND, UI::Shell::PathCreateFromUrlW};
    use ::windows::core::{PCWSTR, PWSTR};
    use appx::native_path::{MAX_NATIVE_PATH_UNITS, file_uri, file_uri_string};
    use std::{
        ffi::OsString,
        os::windows::ffi::OsStringExt,
        time::{SystemTime, UNIX_EPOCH},
    };

    fn from_uri(uri: &HSTRING) -> OsString {
        let mut output = vec![0u16; MAX_NATIVE_PATH_UNITS + 1];
        let mut capacity = output.len() as u32;
        unsafe {
            PathCreateFromUrlW(
                PCWSTR(uri.as_ptr()),
                PWSTR(output.as_mut_ptr()),
                &mut capacity,
                0,
            )
            .unwrap();
        }
        let length = output.iter().position(|&unit| unit == 0).unwrap();
        OsString::from_wide(&output[..length])
    }

    #[test]
    fn file_uris_escape_metacharacters_and_preserve_unicode() {
        let path = Path::new(r"C:\Editor space # 100% 日本語\FragileNotepad.ShellIntegration.msix");
        let uri = file_uri_string(path).unwrap();
        let text = uri.to_string_lossy();
        assert!(text.starts_with("file:///C:/"));
        assert!(text.contains("%20"));
        assert!(text.contains("%23"));
        assert!(text.contains("%25"));
        assert!(text.contains("日本語"));
        assert_eq!(from_uri(&uri), path.as_os_str());
    }

    #[test]
    fn file_uris_normalize_verbatim_drive_and_unc_prefixes() {
        for (verbatim, ordinary) in [
            (r"\\?\C:\Editor #\shell.msix", r"C:\Editor #\shell.msix"),
            (
                r"\\?\C:\.hidden\COM10\shell.msix",
                r"C:\.hidden\COM10\shell.msix",
            ),
            (
                r"\\?\UNC\server\share\Editor #\shell.msix",
                r"\\server\share\Editor #\shell.msix",
            ),
            (
                r"\\?\UNC\server.\share\Editor #\shell.msix",
                r"\\server.\share\Editor #\shell.msix",
            ),
        ] {
            assert_eq!(
                file_uri_string(Path::new(verbatim)).unwrap(),
                file_uri_string(Path::new(ordinary)).unwrap(),
            );
        }
    }

    #[test]
    fn verbatim_paths_that_change_meaning_without_the_prefix_are_rejected() {
        for path in [
            r"\\?\C:\Editor.\shell.msix",
            r"\\?\C:\Editor \shell.msix",
            r"\\?\C:\Editor\shell.msix.",
            r"\\?\C:\Editor\shell.msix ",
            r"\\?\C:\Editor\.\shell.msix",
            r"\\?\C:\Editor\..\shell.msix",
            r"\\?\C:\Editor/subdir\shell.msix",
            r"\\?\C:/Editor\shell.msix",
            r"\\?\C:\Editor\\subdir\shell.msix",
            r"\\?\C:\Editor:stream\shell.msix",
            r"\\?\C:\Editor?\shell.msix",
            r"\\?\C:\Editor|\shell.msix",
            r"\\?\C:\NUL\shell.msix",
            r"\\?\C:\nul.txt\shell.msix",
            r"\\?\C:\NUL .txt\shell.msix",
            r"\\?\C:\COM1\shell.msix",
            r"\\?\C:\LPT².txt\shell.msix",
            r"\\?\UNC\server\share\Editor.\shell.msix",
            r"\\?\UNC\server\share\Editor \shell.msix",
            r"\\?\UNC\server \share\Editor\shell.msix",
            r"\\?\UNC\server\share\..\shell.msix",
        ] {
            assert_eq!(
                file_uri_string(Path::new(path)).unwrap_err().code(),
                E_INVALIDARG,
                "{path}"
            );
            // Rejection must happen before inspecting or deploying a package.
            assert_eq!(register(Path::new(path)).unwrap_err().code(), E_INVALIDARG);
        }
    }

    #[test]
    fn invalid_uri_paths_are_rejected() {
        for path in [
            Path::new("relative.msix"),
            Path::new("C:\\bad\0.msix"),
            Path::new(r"\\?\Volume{00000000-0000-0000-0000-000000000000}\shell.msix"),
            Path::new(r"\\?\UNC\.\share\shell.msix"),
            Path::new(r"\\.\C:\Editor\shell.msix"),
        ] {
            assert_eq!(file_uri_string(path).unwrap_err().code(), E_INVALIDARG);
        }
    }

    #[test]
    fn external_location_uri_has_no_query_or_fragment() {
        on_mta(|| {
            let uri = file_uri(Path::new(r"C:\Editor # 100% 日本語"))?;
            assert_eq!(uri.SchemeName()?, "file");
            assert!(uri.Query()?.is_empty());
            assert!(uri.Fragment()?.is_empty());
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn missing_package_fails_before_any_deployment() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dll = std::env::temp_dir()
            .join(format!(
                "FragileNotepadShellMissing-{}-{stamp}",
                std::process::id()
            ))
            .join("fragile_notepad_shell.dll");
        let code = register(&dll).unwrap_err().code();
        assert!(
            code == HRESULT::from_win32(ERROR_FILE_NOT_FOUND.0)
                || code == HRESULT::from_win32(ERROR_PATH_NOT_FOUND.0)
        );
    }
}
