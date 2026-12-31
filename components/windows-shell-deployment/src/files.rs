//! Files shipped inside the setup tool and the copies maintained beside the editor.

use std::{
    fs::{self, File},
    io::Write,
    path::Path,
};

use crate::{Result, trust};

pub const TEMPLATE: &[u8] = include_bytes!(concat!(
    "../../../target/windows-shell/",
    env!("PACKAGE_NAME"),
    ".unsigned.msix"
));
const TEMPLATE_HASH: &str = include_str!("../../../target/windows-shell/template.sha256");
pub const INPUTS: &str = include_str!("../../../target/windows-shell/inputs.sha256");
const EDITOR_HASH: &str = include_str!("../../../target/windows-shell/editor.sha256");
const DLL: &[u8] =
    include_bytes!("../../../target/windows-shell/release/fragile_notepad_shell.dll");
pub const DLL_NAME: &str = "fragile_notepad_shell.dll";
pub const EDITOR: &str = "fragile-notepad.exe";
pub const TOOL: &str = "fragile-shell-deploy.exe";
pub const MSIX: &str = concat!(env!("PACKAGE_NAME"), ".msix");
pub const STATE_FILE: &str = "shell-state.json";
pub const LOCK: &str = "shell-setup.lock";
pub const STAGED: &str = "shell-next.msix";

const ASSETS: [(&str, &[u8]); 3] = [
    (
        "StoreLogo.png",
        include_bytes!("../../../target/app-icons/Assets/StoreLogo.png"),
    ),
    (
        "Square44x44Logo.png",
        include_bytes!("../../../target/app-icons/Assets/Square44x44Logo.png"),
    ),
    (
        "Square150x150Logo.png",
        include_bytes!("../../../target/app-icons/Assets/Square150x150Logo.png"),
    ),
];

pub fn dll_changed(dir: &Path) -> bool {
    !fs::read(dir.join(DLL_NAME)).is_ok_and(|contents| contents == DLL)
}

pub fn check_build(dir: &Path) -> Result<()> {
    if trust::sha256(&fs::read(dir.join(EDITOR))?)? != EDITOR_HASH
        || trust::sha256(TEMPLATE)? != TEMPLATE_HASH
    {
        return Err("The installed editor or embedded MSIX differs from this build".into());
    }
    Ok(())
}

pub fn check_installed(dir: &Path, dll_sha256: &str) -> Result<()> {
    if trust::sha256(&fs::read(dir.join(DLL_NAME))?)? != dll_sha256 || !dir.join(EDITOR).is_file() {
        return Err("Run setup to repair the installed Explorer files".into());
    }
    Ok(())
}

pub fn check_new_install(dir: &Path) -> Result<()> {
    fn require_absent(path: &Path) -> Result<()> {
        if path.try_exists()? {
            return Err("Choose a folder without existing Explorer integration files".into());
        }
        Ok(())
    }
    for name in [TOOL, MSIX, STAGED, LOCK] {
        require_absent(&dir.join(name))?;
    }
    // Only files written by replace() have a temporary .new sibling.
    let files = [DLL_NAME, STATE_FILE].map(|name| dir.join(name));
    let logos = ASSETS.map(|(name, _)| dir.join("Assets").join(name));
    for path in files.into_iter().chain(logos) {
        require_absent(&path)?;
        require_absent(&path.with_added_extension("new"))?;
    }
    Ok(())
}

pub fn write_external(dir: &Path) -> Result<String> {
    let assets = dir.join("Assets");
    fs::create_dir_all(&assets)?;
    for (name, contents) in ASSETS {
        replace(&assets.join(name), contents)?;
    }
    replace(&dir.join(DLL_NAME), DLL)?;
    trust::sha256(DLL)
}

pub fn remove_component(dir: &Path) -> Result<()> {
    let assets = dir.join("Assets");
    for (name, _) in ASSETS {
        remove_file(&assets.join(name))?;
    }
    if let Err(e) = fs::remove_dir(assets)
        && !matches!(
            e.kind(),
            std::io::ErrorKind::NotFound | std::io::ErrorKind::DirectoryNotEmpty
        )
    {
        return Err(e.into());
    }
    for name in [DLL_NAME, MSIX, STAGED] {
        remove_file(&dir.join(name))?;
    }
    Ok(())
}

pub fn remove_file(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

pub fn replace(path: &Path, bytes: &[u8]) -> Result<()> {
    if fs::read(path).is_ok_and(|existing| existing == bytes) {
        return Ok(());
    }
    let temp = path.with_added_extension("new");
    remove_file(&temp)?;
    let mut out = File::create_new(&temp)?;
    let written = out.write_all(bytes).and_then(|()| out.sync_all());
    drop(out);
    if let Err(err) = written.and_then(|()| fs::rename(&temp, path)) {
        remove_file(&temp)?;
        return Err(err.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::FILE_SHARE_READ;

    #[test]
    fn locked_file_can_be_reused_and_failed_replace_leaves_no_temp_file() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("fragile-replace-{}", std::process::id()));
        fs::create_dir(&dir)?;
        let path = dir.join(DLL_NAME);
        replace(&path, b"installed")?;
        let reader = File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ.0)
            .open(&path)?;
        replace(&path, b"installed")?;
        assert!(replace(&path, b"upgrade").is_err());
        assert!(!path.with_added_extension("new").try_exists()?);
        assert_eq!(fs::read(&path)?, b"installed");
        drop(reader);
        replace(&path, b"upgrade")?;
        assert_eq!(fs::read(&path)?, b"upgrade");
        fs::remove_file(path)?;
        fs::remove_dir(dir)?;
        Ok(())
    }
}
