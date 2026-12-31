//! Distinguish the setup process account from the owner of the Explorer desktop.

use windows::{
    Win32::{
        Foundation::{E_FAIL, E_INVALIDARG, HANDLE, HLOCAL},
        Security::{
            Authorization::ConvertSidToStringSidW, GetTokenInformation, LookupAccountNameW, PSID,
            SECURITY_MAX_SID_SIZE, SID_NAME_USE, SidTypeUser, TOKEN_QUERY, TOKEN_USER, TokenUser,
        },
        System::{
            RemoteDesktop::{
                ProcessIdToSessionId, WTSDomainName, WTSFreeMemory, WTSGetActiveConsoleSessionId,
                WTSQuerySessionInformationW, WTSUserName,
            },
            Threading::{
                GetCurrentProcess, GetCurrentProcessId, OpenProcess, OpenProcessToken,
                PROCESS_QUERY_LIMITED_INFORMATION,
            },
        },
        UI::WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId},
    },
    core::{Error, HSTRING, Owned, PCWSTR, PWSTR, Result},
};

/// Copy a SID while its token or security descriptor is still alive.
pub(crate) fn sid_text(sid: PSID) -> windows::core::Result<String> {
    if sid.is_invalid() {
        return Err(Error::new(E_INVALIDARG, "Missing security identifier"));
    }
    let mut text = PWSTR::null();
    unsafe {
        ConvertSidToStringSidW(sid, &mut text)?;
        let _storage = Owned::new(HLOCAL(text.0.cast()));
        Ok(text.to_string()?)
    }
}

fn process_sid(process: HANDLE) -> Result<String> {
    // GetTokenInformation writes a TOKEN_USER followed by the SID it references.
    #[repr(C)]
    struct UserInfo {
        user: TOKEN_USER,
        sid: [u8; SECURITY_MAX_SID_SIZE as usize],
    }
    let mut info = UserInfo {
        user: TOKEN_USER::default(),
        sid: [0; SECURITY_MAX_SID_SIZE as usize],
    };
    unsafe {
        let mut token = Owned::<HANDLE>::default();
        OpenProcessToken(process, TOKEN_QUERY, &mut *token)?;
        let mut size = 0;
        GetTokenInformation(
            *token,
            TokenUser,
            Some((&raw mut info).cast()),
            size_of::<UserInfo>() as u32,
            &mut size,
        )?;
        sid_text(info.user.User.Sid)
    }
}

pub(crate) fn current_sid() -> Result<String> {
    process_sid(unsafe { GetCurrentProcess() })
}

// Session 0 has no desktop shell. Resolve the active console account by its
// qualified name so a local user cannot be mistaken for a domain namesake.
fn console_sid() -> Result<String> {
    let unavailable = || Error::new(E_FAIL, "Could not identify the active console user");
    let session = unsafe { WTSGetActiveConsoleSessionId() };
    if session == 0 || session == u32::MAX {
        return Err(unavailable());
    }
    let query = |field| -> Result<String> {
        let mut buffer = PWSTR::null();
        let mut bytes = 0;
        unsafe {
            WTSQuerySessionInformationW(None, session, field, &mut buffer, &mut bytes)?;
            if buffer.is_null() {
                return Err(unavailable());
            }
            let value = buffer.to_string();
            WTSFreeMemory(buffer.0.cast());
            Ok(value?)
        }
    };
    let user = query(WTSUserName)?;
    let domain = query(WTSDomainName)?;
    if user.is_empty() || domain.is_empty() {
        return Err(unavailable());
    }

    let mut sid_bytes = SECURITY_MAX_SID_SIZE;
    let mut storage = [0u32; SECURITY_MAX_SID_SIZE as usize / size_of::<u32>()];
    let sid = PSID(storage.as_mut_ptr().cast());
    let mut output = vec![0u16; domain.encode_utf16().count() + 1];
    let mut chars = output.len() as u32;
    let mut kind = SID_NAME_USE::default();
    unsafe {
        LookupAccountNameW(
            PCWSTR::null(),
            &HSTRING::from(format!(r"{domain}\{user}")),
            Some(sid),
            &mut sid_bytes,
            Some(PWSTR(output.as_mut_ptr())),
            &mut chars,
            &mut kind,
        )?;
        if kind != SidTypeUser || session != WTSGetActiveConsoleSessionId() {
            return Err(unavailable());
        }
    }
    sid_text(sid)
}

/// Identify the owner of the shell on this desktop, which may differ from
/// the administrator whose credentials were entered at a UAC prompt.
pub(crate) fn interactive_sid() -> Result<String> {
    unsafe {
        let shell = GetShellWindow();
        if shell.is_invalid() {
            let mut session = 0;
            ProcessIdToSessionId(GetCurrentProcessId(), &mut session)?;
            if session == 0 {
                return console_sid();
            }
            return Err(Error::new(E_FAIL, "No desktop shell in this session"));
        }
        let mut pid = 0;
        if GetWindowThreadProcessId(shell, Some(&mut pid)) == 0 {
            return Err(Error::new(E_FAIL, "Could not identify the desktop shell"));
        }
        let process = Owned::new(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)?);
        process_sid(*process)
    }
}
