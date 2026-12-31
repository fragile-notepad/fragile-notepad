//! Trust exactly one public code-signing certificate in LocalMachine\TrustedPeople.
//! The SHA-1 thumbprint is for Windows tooling. Removal requires the entire DER.

use windows::{
    Win32::{Foundation::CRYPT_E_NOT_FOUND, Security::Cryptography::*},
    core::{Error, PCWSTR, w},
};

use crate::Result;

fn hash(bytes: &[u8], algorithm: PCWSTR) -> Result<Vec<u8>> {
    let mut output = [0u8; 32];
    let mut length = output.len() as u32;
    unsafe {
        CryptHashCertificate2(
            algorithm,
            0,
            None,
            Some(bytes),
            Some(output.as_mut_ptr()),
            &mut length,
        )?;
    }
    Ok(output[..length as usize].to_vec())
}

fn hex(bytes: Vec<u8>) -> String {
    use std::fmt::Write;
    let mut text = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        write!(&mut text, "{b:02X}").unwrap();
    }
    text
}

pub fn sha256(bytes: &[u8]) -> Result<String> {
    Ok(hex(hash(bytes, BCRYPT_SHA256_ALGORITHM)?))
}

pub fn thumbprint(der: &[u8]) -> Result<String> {
    Ok(hex(hash(der, BCRYPT_SHA1_ALGORITHM)?))
}

struct Store(HCERTSTORE);
impl Drop for Store {
    fn drop(&mut self) {
        unsafe {
            let _ = CertCloseStore(Some(self.0), 0);
        }
    }
}

impl Store {
    fn open(write: bool) -> Result<Self> {
        let mut flags = CERT_OPEN_STORE_FLAGS(CERT_SYSTEM_STORE_LOCAL_MACHINE);
        if !write {
            flags |= CERT_STORE_READONLY_FLAG | CERT_STORE_OPEN_EXISTING_FLAG;
        }
        // The physical registry store excludes certificates inherited from Group Policy.
        let store = unsafe {
            CertOpenStore(
                CERT_STORE_PROV_SYSTEM_REGISTRY_W,
                X509_ASN_ENCODING,
                None,
                flags,
                Some(w!("TrustedPeople").as_ptr().cast()),
            )?
        };
        Ok(Self(store))
    }

    fn find(&self, der: &[u8], remove: bool) -> Result<bool> {
        let mut bytes = hash(der, BCRYPT_SHA1_ALGORITHM)?;
        let blob = CRYPT_INTEGER_BLOB {
            cbData: bytes.len() as u32,
            pbData: bytes.as_mut_ptr(),
        };
        unsafe {
            let cert = CertFindCertificateInStore(
                self.0,
                X509_ASN_ENCODING,
                0,
                CERT_FIND_SHA1_HASH,
                Some((&raw const blob).cast()),
                None,
            );
            if cert.is_null() {
                let err = Error::from_thread();
                return if err.code() == CRYPT_E_NOT_FOUND {
                    Ok(false)
                } else {
                    Err(err.into())
                };
            }
            let actual =
                std::slice::from_raw_parts((*cert).pbCertEncoded, (*cert).cbCertEncoded as usize);
            if actual != der {
                let _ = CertFreeCertificateContext(Some(cert));
                return Err("Different certificate with the recorded thumbprint".into());
            }
            if remove {
                // CertDeleteCertificateFromStore consumes this reference, even on failure.
                CertDeleteCertificateFromStore(cert)?;
            } else {
                let _ = CertFreeCertificateContext(Some(cert));
            }
        }
        Ok(true)
    }
}

pub fn contains(der: &[u8]) -> Result<bool> {
    Store::open(false)?.find(der, false)
}

pub fn add(der: &[u8]) -> Result<()> {
    let store = Store::open(true)?;
    unsafe {
        CertAddEncodedCertificateToStore(
            Some(store.0),
            X509_ASN_ENCODING,
            der,
            CERT_STORE_ADD_NEW,
            None,
        )?;
    }
    Ok(())
}

pub fn remove(der: &[u8]) -> Result<()> {
    Store::open(true)?.find(der, true)?;
    Ok(())
}
