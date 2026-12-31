use super::*;
use std::{env, process::Command};
use windows::{
    Win32::Foundation::{CRYPT_E_NO_KEY_PROPERTY, NTE_INVALID_HANDLE},
    core::BOOL,
};

// NCryptIsKeyHandle only identifies handle type. Ask for a property that
// succeeds for any live RSA key and require NTE_INVALID_HANDLE after release.
pub(super) fn check_closed(handle: NCRYPT_KEY_HANDLE) -> Result<(), String> {
    let mut size = 0;
    let result = unsafe {
        NCryptGetProperty(
            handle.into(),
            NCRYPT_LENGTH_PROPERTY,
            None,
            &mut size,
            Default::default(),
        )
    };
    println!("After release NCryptGetProperty(Length) = {result:?}");
    match result {
        Err(error) if error.code() == NTE_INVALID_HANDLE => Ok(()),
        Err(error) => Err(step("NCryptGetProperty after release")(error)),
        Ok(()) => Err("The released key handle can still obtain the RSA length".into()),
    }
}

#[test]
fn signs_embedded_msix_without_installing_trust() -> Result<(), String> {
    let dir = env::temp_dir().join(format!("fragile-shell-sign-test-{}", std::process::id()));
    fs::create_dir(&dir).map_err(|e| e.to_string())?;
    let path = dir.join("identity.msix");
    let result = check_msix(&path);
    if path.exists() {
        fs::remove_file(&path).map_err(|e| e.to_string())?;
    }
    fs::remove_dir(dir).map_err(|e| e.to_string())?;
    result
}

fn check_msix(path: &Path) -> Result<(), String> {
    let public = sign_template(path)?;
    println!(
        "SignerSignEx2 signed the embedded MSIX. WinVerifyTrust matched its public certificate and returned {CERT_E_UNTRUSTEDROOT:?} before trust."
    );
    if verify(path).is_ok() {
        return Err("WinVerifyTrust accepted an untrusted certificate".into());
    }
    let cert = unsafe { CertCreateCertificateContext(X509_ASN_ENCODING, &public) };
    if cert.is_null() {
        return Err(step("CertCreateCertificateContext")(Error::from_thread()));
    }
    let cert = certificate::Certificate(cert);
    let mut handle = HCRYPTPROV_OR_NCRYPT_KEY_HANDLE::default();
    let mut owned = BOOL::default();
    let acquired = unsafe {
        CryptAcquireCertificatePrivateKey(
            cert.0,
            CRYPT_ACQUIRE_ONLY_NCRYPT_KEY_FLAG
                | CRYPT_ACQUIRE_SILENT_FLAG
                | CRYPT_ACQUIRE_COMPARE_KEY_FLAG,
            None,
            &mut handle,
            None,
            Some(&mut owned),
        )
    };
    match acquired {
        Err(e) if e.code() == CRYPT_E_NO_KEY_PROPERTY => {
            println!(
                "CNG key handle closed. CryptAcquireCertificatePrivateKey returned {CRYPT_E_NO_KEY_PROPERTY:?}."
            );
        }
        Err(e) => return Err(step("CryptAcquireCertificatePrivateKey")(e)),
        Ok(()) => {
            if owned.as_bool() {
                unsafe { NCryptFreeObject(NCRYPT_HANDLE(handle.0)) }
                    .map_err(step("NCryptFreeObject"))?;
            }
            return Err("The public certificate still has a usable private key".into());
        }
    }

    if let Some(tool) = env::var_os("FRAGILE_TEST_SIGNTOOL") {
        let output = Command::new(tool)
            .args(["verify", "/pa", "/v"])
            .current_dir(path.parent().unwrap())
            .arg(path.file_name().unwrap())
            .output()
            .map_err(|e| format!("SignTool launch failed ({e})"))?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        println!("SignTool exit {}\n{stdout}{stderr}", output.status);
        if output.status.success() || !stdout.contains(crate::PUBLISHER.trim_start_matches("CN=")) {
            return Err("SignTool did not report the expected untrusted signer".into());
        }
    }
    let before = fs::read(path).map_err(|e| e.to_string())?;
    if sign_template(path).is_ok() || fs::read(path).map_err(|e| e.to_string())? != before {
        return Err("Signing changed a pre-existing file".into());
    }
    Ok(())
}
