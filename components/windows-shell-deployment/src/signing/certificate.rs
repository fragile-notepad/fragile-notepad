use windows::{
    Win32::{
        Foundation::{FILETIME, SYSTEMTIME},
        Security::Cryptography::*,
        System::{SystemInformation::GetSystemTimeAsFileTime, Time::FileTimeToSystemTime},
    },
    core::{Error, HSTRING, PCSTR, PSTR},
};

use super::step;

pub(super) struct Certificate(pub(super) *const CERT_CONTEXT);

impl Certificate {
    pub(super) fn encoded(&self) -> &[u8] {
        unsafe {
            let cert = &*self.0;
            std::slice::from_raw_parts(cert.pbCertEncoded, cert.cbCertEncoded as usize)
        }
    }
}

impl Drop for Certificate {
    fn drop(&mut self) {
        unsafe {
            let _ = CertFreeCertificateContext(Some(self.0));
        }
    }
}

fn blob(value: &mut [u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB {
        cbData: value.len() as u32,
        pbData: value.as_mut_ptr(),
    }
}

// The input must be the Windows structure specified by the X509_* type.
unsafe fn encode<T>(kind: PCSTR, value: &T) -> Result<Vec<u8>, String> {
    let data = std::ptr::from_ref(value).cast();
    let mut size = 0;
    unsafe {
        CryptEncodeObject(X509_ASN_ENCODING, kind, data, None, &mut size)
            .map_err(step("CryptEncodeObject size"))?;
        let mut bytes = vec![0; size as usize];
        CryptEncodeObject(
            X509_ASN_ENCODING,
            kind,
            data,
            Some(bytes.as_mut_ptr()),
            &mut size,
        )
        .map_err(step("CryptEncodeObject"))?;
        bytes.truncate(size as usize);
        Ok(bytes)
    }
}

fn extension(oid: PCSTR, value: &mut [u8], critical: bool) -> CERT_EXTENSION {
    CERT_EXTENSION {
        pszObjId: PSTR(oid.0.cast_mut()),
        fCritical: critical.into(),
        Value: blob(value),
    }
}

fn end_time() -> Result<SYSTEMTIME, String> {
    const VALID_SECONDS: u64 = 3650 * 24 * 60 * 60;
    let now = unsafe { GetSystemTimeAsFileTime() };
    let ticks = ((now.dwHighDateTime as u64) << 32) | now.dwLowDateTime as u64;
    let end = ticks + VALID_SECONDS * 10_000_000;
    let filetime = FILETIME {
        dwLowDateTime: end as u32,
        dwHighDateTime: (end >> 32) as u32,
    };
    let mut result = SYSTEMTIME::default();
    unsafe { FileTimeToSystemTime(&filetime, &mut result) }
        .map_err(step("FileTimeToSystemTime"))?;
    Ok(result)
}

/// The context borrows the CNG key until the caller finishes signing.
pub(super) fn create(key: NCRYPT_KEY_HANDLE) -> Result<Certificate, String> {
    let name = HSTRING::from(crate::PUBLISHER);
    let mut name_size = 0;
    let mut subject = unsafe {
        CertStrToNameW(
            X509_ASN_ENCODING,
            &name,
            CERT_X500_NAME_STR,
            None,
            None,
            &mut name_size,
            None,
        )
        .map_err(step("CertStrToNameW size"))?;
        let mut bytes = vec![0; name_size as usize];
        CertStrToNameW(
            X509_ASN_ENCODING,
            &name,
            CERT_X500_NAME_STR,
            None,
            Some(bytes.as_mut_ptr()),
            &mut name_size,
            None,
        )
        .map_err(step("CertStrToNameW"))?;
        bytes
    };

    let mut key_usage = CERT_DIGITAL_SIGNATURE_KEY_USAGE as u8;
    let usage = CRYPT_BIT_BLOB {
        cbData: 1,
        pbData: &mut key_usage,
        cUnusedBits: 7,
    };
    let mut oid = PSTR(szOID_PKIX_KP_CODE_SIGNING.0.cast_mut());
    let eku = CTL_USAGE {
        cUsageIdentifier: 1,
        rgpszUsageIdentifier: &mut oid,
    };
    let mut constraints = unsafe {
        encode(
            X509_BASIC_CONSTRAINTS2,
            &CERT_BASIC_CONSTRAINTS2_INFO::default(),
        )?
    };
    let mut usage = unsafe { encode(X509_KEY_USAGE, &usage)? };
    let mut eku = unsafe { encode(X509_ENHANCED_KEY_USAGE, &eku)? };
    let mut extensions = [
        extension(szOID_BASIC_CONSTRAINTS2, &mut constraints, true),
        extension(szOID_KEY_USAGE, &mut usage, true),
        extension(szOID_ENHANCED_KEY_USAGE, &mut eku, false),
    ];
    let list = CERT_EXTENSIONS {
        cExtension: extensions.len() as u32,
        rgExtension: extensions.as_mut_ptr(),
    };
    let algorithm = CRYPT_ALGORITHM_IDENTIFIER {
        pszObjId: PSTR(szOID_RSA_SHA256RSA.0.cast_mut()),
        ..Default::default()
    };
    let end = end_time()?;
    let cert = unsafe {
        CertCreateSelfSignCertificate(
            Some(HCRYPTPROV_OR_NCRYPT_KEY_HANDLE(key.0)),
            &blob(&mut subject),
            CERT_CREATE_SELFSIGN_NO_KEY_INFO,
            None,
            Some(&algorithm),
            None,
            Some(&end),
            Some(&list),
        )
    };
    if cert.is_null() {
        return Err(step("CertCreateSelfSignCertificate")(Error::from_thread()));
    }
    let cert = Certificate(cert);
    // No provider name or key container is written to the certificate. The
    // caller remains the sole owner of the ephemeral key handle.
    let link = CERT_KEY_CONTEXT {
        cbSize: size_of::<CERT_KEY_CONTEXT>() as u32,
        Anonymous: CERT_KEY_CONTEXT_0 { hNCryptKey: key },
        dwKeySpec: CERT_NCRYPT_KEY_SPEC.0,
    };
    unsafe {
        CertSetCertificateContextProperty(
            cert.0,
            CERT_KEY_CONTEXT_PROP_ID,
            CERT_STORE_NO_CRYPT_RELEASE_FLAG.0 | CERT_SET_PROPERTY_INHIBIT_PERSIST_FLAG,
            Some((&raw const link).cast()),
        )
    }
    .map_err(step("CertSetCertificateContextProperty CNG"))?;
    Ok(cert)
}
