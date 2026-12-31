use std::path::Path;

use windows::{
    Win32::{
        Foundation::{CERT_E_EXPIRED, CERT_E_UNTRUSTEDROOT, HANDLE, HWND, S_OK},
        Security::WinTrust::*,
    },
    core::{Error, HRESULT, HSTRING, PCWSTR},
};

use super::step;

/// Return the signing certificate's DER only after Windows accepts this MSIX.
pub(crate) fn verify(path: &Path) -> Result<Vec<u8>, String> {
    let (status, public) = inspect(path)?;
    if status != S_OK {
        return Err(step("WinVerifyTrust")(Error::from_hresult(status)));
    }
    Ok(public)
}

/// Reading the signer before enrollment also needs the untrusted-root result.
/// Never use that result alone to decide which certificate to trust.
pub(super) fn inspect(path: &Path) -> Result<(HRESULT, Vec<u8>), String> {
    let name = HSTRING::from(path.as_os_str());
    let mut file = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: PCWSTR(name.as_ptr()),
        ..Default::default()
    };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut file },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let status =
        HRESULT(unsafe { WinVerifyTrust(HWND::default(), &mut action, (&raw mut data).cast()) });
    let result = if matches!(status, S_OK | CERT_E_UNTRUSTEDROOT | CERT_E_EXPIRED) {
        unsafe { signer_der(data.hWVTStateData) }
            .ok_or_else(|| format!("WinVerifyTrust returned {status:?} without an MSIX signer"))
    } else {
        Err(step("WinVerifyTrust")(Error::from_hresult(status)))
    };
    data.dwStateAction = WTD_STATEACTION_CLOSE;
    unsafe { WinVerifyTrust(HWND::default(), &mut action, (&raw mut data).cast()) };
    Ok((status, result?))
}

// The returned Windows certificates are borrowed until WTD_STATEACTION_CLOSE.
unsafe fn signer_der(state: HANDLE) -> Option<Vec<u8>> {
    unsafe {
        if state.is_invalid() {
            return None;
        }
        let data = WTHelperProvDataFromStateData(state).as_mut()?;
        let signer = WTHelperGetProvSignerFromChain(data, 0, false, 0).as_mut()?;
        let leaf = WTHelperGetProvCertFromChain(signer, 0)
            .as_ref()?
            .pCert
            .as_ref()?;
        Some(std::slice::from_raw_parts(leaf.pbCertEncoded, leaf.cbCertEncoded as usize).to_vec())
    }
}
