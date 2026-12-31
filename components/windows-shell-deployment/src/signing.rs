//! Sign only the MSIX embedded in this build. The caller owns the protected
//! staging directory and decides when to trust the returned public certificate.

use std::{
    ffi::c_void,
    fs::{self, File},
    io::Write,
    path::Path,
};

use windows::{
    Win32::{Foundation::CERT_E_UNTRUSTEDROOT, Security::Cryptography::*},
    core::{Error, HSTRING, IUnknown, Owned, PCSTR, PCWSTR},
};

mod certificate;
#[cfg(test)]
mod tests;
mod verify;

pub(crate) use verify::verify;

/// Compare an existing signature before restoring a missing trust entry.
/// This does not authorize deployment. That still requires successful trust.
pub fn signer_status(path: &Path, public: &[u8]) -> Result<windows::core::HRESULT, String> {
    let (status, signer) = verify::inspect(path)?;
    if signer != public {
        return Err("The MSIX signer differs from the installed certificate".into());
    }
    Ok(status)
}

fn step(name: &'static str) -> impl Fn(Error) -> String {
    move |error| format!("{name} failed ({:?}) {}", error.code(), error.message())
}

/// Create a new file under an already secured installation directory. No
/// existing file, certificate or key can be selected as a signing input.
pub(crate) fn sign_template(path: &Path) -> Result<Vec<u8>, String> {
    let mut file =
        File::create_new(path).map_err(|e| format!("Create staged MSIX failed ({e})"))?;
    file.write_all(crate::files::TEMPLATE)
        .and_then(|()| file.sync_all())
        .map_err(|e| format!("Write staged MSIX failed ({e})"))?;
    drop(file);
    if fs::read(path).map_err(|e| format!("Read staged MSIX failed ({e})"))?
        != crate::files::TEMPLATE
    {
        return Err("Staged MSIX differs from the embedded template".into());
    }

    let _apartment = crate::appx::Apartment::enter().map_err(step("RoInitialize"))?;
    sign_staged(path)
}

fn sign_staged(path: &Path) -> Result<Vec<u8>, String> {
    let mut provider = Owned::<NCRYPT_PROV_HANDLE>::default();
    let mut key = Owned::<NCRYPT_KEY_HANDLE>::default();
    // A null key name asks the Microsoft software provider for an ephemeral
    // key. Owned closes both handles on all exits, including signing errors.
    unsafe {
        NCryptOpenStorageProvider(&mut *provider, MS_KEY_STORAGE_PROVIDER, 0)
            .map_err(step("NCryptOpenStorageProvider"))?;
        NCryptCreatePersistedKey(
            *provider,
            &mut *key,
            NCRYPT_RSA_ALGORITHM,
            PCWSTR::null(),
            CERT_KEY_SPEC(0),
            NCRYPT_FLAGS(0),
        )
        .map_err(step("NCryptCreatePersistedKey"))?;
        NCryptSetProperty(
            (*key).into(),
            NCRYPT_LENGTH_PROPERTY,
            &3072u32.to_le_bytes(),
            NCRYPT_FLAGS(0),
        )
        .map_err(step("NCryptSetProperty length"))?;
        NCryptSetProperty(
            (*key).into(),
            NCRYPT_KEY_USAGE_PROPERTY,
            &NCRYPT_ALLOW_SIGNING_FLAG.to_le_bytes(),
            NCRYPT_FLAGS(0),
        )
        .map_err(step("NCryptSetProperty usage"))?;
        NCryptFinalizeKey(*key, NCRYPT_FLAGS(0)).map_err(step("NCryptFinalizeKey"))?;
    }
    let cert = certificate::create(*key)?;
    let public = cert.encoded().to_vec();
    let result = sign_msix(path, &cert);
    drop(cert);
    // The MSIX signer only borrows the handle. Release it explicitly so a
    // failed close is reported even if the SIP also reported a signing error.
    let handle = std::mem::take(&mut *key);
    let closed = unsafe { NCryptFreeObject(handle.into()) }.map_err(step("NCryptFreeObject key"));
    if let Err(error) = closed {
        return Err(match result {
            Ok(()) => error,
            Err(signing) => format!("{signing}. {error}"),
        });
    }
    #[cfg(test)]
    tests::check_closed(handle)?;
    drop(provider);
    result?;

    // A newly generated leaf cannot already be trusted. Check the APPX SIP
    // result and match the embedded signer before any machine store change.
    let (status, signer) = verify::inspect(path)?;
    if status != CERT_E_UNTRUSTEDROOT || signer != public {
        return Err(format!(
            "Unexpected signer or trust on new MSIX (WinVerifyTrust {status:?})"
        ));
    }
    Ok(public)
}

// Layouts from Microsoft's "How to programmatically sign an app package".
// SignerSignEx2 passes the same arguments back to the APPX SIP through data.
#[repr(C)]
#[derive(Default)]
struct SignerSignEx2Params {
    flags: SIGNER_SIGN_FLAGS,
    subject: *const SIGNER_SUBJECT_INFO,
    cert: *const SIGNER_CERT,
    signature: *const SIGNER_SIGNATURE_INFO,
    provider: *const SIGNER_PROVIDER_INFO,
    timestamp_flags: SIGNER_TIMESTAMP_FLAGS,
    algorithm: PCSTR,
    timestamp_url: PCWSTR,
    attributes: *const CRYPT_ATTRIBUTES,
    data: *mut AppxSipClientData,
    signer_context: *mut *mut SIGNER_CONTEXT,
    policy: *const CERT_STRONG_SIGN_PARA,
    reserved: *const c_void,
}

#[repr(C)]
struct AppxSipClientData {
    params: *mut SignerSignEx2Params,
    // Drop calls IUnknown::Release when the SIP returns a non-null object.
    state: Option<IUnknown>,
}

fn sign_msix(path: &Path, cert: &certificate::Certificate) -> Result<(), String> {
    let name = HSTRING::from(path.as_os_str());
    let mut file = SIGNER_FILE_INFO {
        cbSize: size_of::<SIGNER_FILE_INFO>() as u32,
        pwszFileName: PCWSTR(name.as_ptr()),
        ..Default::default()
    };
    let mut index = 0;
    let subject = SIGNER_SUBJECT_INFO {
        cbSize: size_of::<SIGNER_SUBJECT_INFO>() as u32,
        pdwIndex: &mut index,
        dwSubjectChoice: SIGNER_SUBJECT_FILE,
        Anonymous: SIGNER_SUBJECT_INFO_0 {
            pSignerFileInfo: &mut file,
        },
    };
    let mut store = SIGNER_CERT_STORE_INFO {
        cbSize: size_of::<SIGNER_CERT_STORE_INFO>() as u32,
        pSigningCert: cert.0,
        dwCertPolicy: SIGNER_CERT_POLICY_CHAIN_NO_ROOT,
        ..Default::default()
    };
    let signer = SIGNER_CERT {
        cbSize: size_of::<SIGNER_CERT>() as u32,
        dwCertChoice: SIGNER_CERT_STORE,
        Anonymous: SIGNER_CERT_0 {
            pCertStoreInfo: &mut store,
        },
        ..Default::default()
    };
    let signature = SIGNER_SIGNATURE_INFO {
        cbSize: size_of::<SIGNER_SIGNATURE_INFO>() as u32,
        algidHash: CALG_SHA_256,
        dwAttrChoice: SIGNER_NO_ATTR,
        ..Default::default()
    };
    let mut params = SignerSignEx2Params {
        subject: &subject,
        cert: &signer,
        signature: &signature,
        ..Default::default()
    };
    let mut sip = AppxSipClientData {
        params: &raw mut params,
        state: None,
    };
    params.data = &raw mut sip;
    // All pointers remain valid through this synchronous call. As in the
    // Microsoft example there is no timestamp request or output signer blob.
    unsafe {
        SignerSignEx2(
            params.flags,
            params.subject,
            params.cert,
            params.signature,
            None,
            None,
            params.algorithm,
            params.timestamp_url,
            None,
            Some(params.data.cast()),
            params.signer_context,
            None,
            None,
        )
    }
    .map_err(step("SignerSignEx2 APPX SIP"))
}
