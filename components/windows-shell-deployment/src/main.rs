//! Short-lived Windows installer helper. Only the installed copy can enroll trust.
mod access;
mod account;
#[path = "../../windows-shell/src/appx/mod.rs"]
mod appx;
mod busy;
mod deployment;
mod files;
#[path = "../../windows-shell/src/os_version.rs"]
mod os_version;
mod packages;
mod signing;
mod state;
mod trust;

use std::{
    env, fs,
    io::Write,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};
use windows::Win32::System::SystemInformation::{
    GetNativeSystemInfo, PROCESSOR_ARCHITECTURE_AMD64, SYSTEM_INFO,
};
use windows::Win32::UI::Shell::IsUserAnAdmin;

use deployment::{InstallMode, UserAction};
use packages::Scope;
use state::State;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const PACKAGE_NAME: &str = env!("PACKAGE_NAME");
const PUBLISHER: &str = env!("PACKAGE_PUBLISHER");
const VERSION: &str = env!("PACKAGE_VERSION");

// NSIS uses these codes to prompt for consent or finish in the desktop account.
#[repr(i32)]
enum Exit {
    Success = 0,
    Failed = 1,
    NotSelected = 3,
    UnsafeDirectory = 5,
    OtherUsers = 10,
    RegisterAsUser = 11,
    RemoveAsUser = 12,
    Busy = 32,
    NeedConsent = 1223,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn log(message: &str) {
    eprintln!("{message}");
    // Elevated setup already captures standard error in NSIS. Do not append
    // to a file that can be redirected by an unprivileged desktop process.
    if unsafe { IsUserAnAdmin() }.as_bool() {
        return;
    }
    if let Some(base) = env::var_os("LOCALAPPDATA") {
        let folder = PathBuf::from(base).join("FragileNotepad");
        let write = || -> std::io::Result<()> {
            fs::create_dir_all(&folder)?;
            let mut file = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(folder.join("shell-deployment.log"))?;
            writeln!(file, "{} {message}", now())
        };
        if let Err(err) = write() {
            eprintln!("Cannot write deployment log. {err}");
        }
    }
}

// Only the two read-only checks take a path. Changes always use the
// installation registered under HKLM, even after an alternate-admin UAC prompt.
enum Command {
    Check(PathBuf),
    CheckRemove(PathBuf),
    Selected,
    User(UserAction),
    Install(InstallMode),
    Remove(Scope),
}

impl Command {
    fn parse(args: &[std::ffi::OsString]) -> Result<Self> {
        let (name, args) = args
            .split_first()
            .ok_or("Missing Explorer setup operation")?;
        Ok(match (name.to_str(), args) {
            (Some("check"), [dir]) => Self::Check(dir.into()),
            (Some("check-remove"), [dir]) => Self::CheckRemove(dir.into()),
            (Some("selected"), []) => Self::Selected,
            (Some("register"), []) => Self::User(UserAction::Register),
            (Some("unregister"), []) => Self::User(UserAction::Unregister),
            (Some("verify"), []) => Self::User(UserAction::Verify),
            (Some("enable"), []) => Self::Install(InstallMode::Enable),
            (Some("maintain"), []) => Self::Install(InstallMode::Maintain),
            (Some("shared"), []) => Self::Install(InstallMode::Shared),
            (Some("disable"), []) => Self::Remove(Scope::CurrentUser),
            (Some("uninstall"), []) => Self::Remove(Scope::AllUsers),
            _ => return Err("Invalid Explorer setup command or arguments".into()),
        })
    }
}

fn check_platform() -> Result<()> {
    let mut cpu = SYSTEM_INFO::default();
    unsafe { GetNativeSystemInfo(&mut cpu) };
    if unsafe { cpu.Anonymous.Anonymous.wProcessorArchitecture } != PROCESSOR_ARCHITECTURE_AMD64
        || os_version::current_menu_generation()? != os_version::MenuGeneration::Modern
    {
        return Err("The Explorer command requires native x64 Windows 11".into());
    }
    Ok(())
}

fn run() -> Result<Exit> {
    use Command::*;

    let args: Vec<_> = env::args_os().skip(1).collect();
    let command = Command::parse(&args)?;
    check_platform()?;
    let dir = match &command {
        Check(dir) | CheckRemove(dir) => dir.clone(),
        _ => state::install_dir()?,
    };
    if let Err(error) = access::check_install_dir(&dir) {
        log(&error);
        return Ok(Exit::UnsafeDirectory);
    }

    // NSIS uses a separate copy for checks, selection and full uninstall.
    if matches!(command, User(_) | Install(_) | Remove(Scope::CurrentUser))
        && env::current_exe()?.canonicalize()? != dir.join(files::TOOL).canonicalize()?
    {
        return Err("Run the deployed Explorer tool from the installed editor directory".into());
    }

    match command {
        Selected => return deployment::selected(&dir),
        User(action) => return deployment::user(&State::load(&dir)?, action),
        _ => {}
    }

    if !unsafe { IsUserAnAdmin() }.as_bool() {
        return Err("Machine setup requires an elevated administrator".into());
    }
    if matches!(command, Check(_)) {
        State::check_destination(&dir)?;
    }
    let removing = matches!(command, CheckRemove(_) | Remove(_));
    if let Err(error) = busy::check(&dir, removing || files::dll_changed(&dir)) {
        log(&error);
        return Ok(Exit::Busy);
    }

    match command {
        Install(mode) => {
            let _lock = state::lock(&dir)?;
            deployment::install(&mut State::load(&dir)?, mode)
        }
        Remove(scope) => {
            let _lock = state::lock(&dir)?;
            deployment::remove(&mut State::load(&dir)?, scope)
        }
        _ => Ok(Exit::Success),
    }
}

fn main() {
    let code = run().unwrap_or_else(|error| {
        log(&format!("Explorer setup failed. {error}"));
        Exit::Failed
    });
    std::process::exit(code as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_read_only_checks_accept_a_directory() {
        for name in ["check", "check-remove"] {
            assert!(Command::parse(&[name.into(), r"C:\app".into()]).is_ok());
            assert!(Command::parse(&[name.into()]).is_err());
        }
        for name in [
            "enable",
            "maintain",
            "shared",
            "disable",
            "uninstall",
            "register",
            "unregister",
            "verify",
            "selected",
        ] {
            assert!(Command::parse(&[name.into()]).is_ok());
            assert!(Command::parse(&[name.into(), r"C:\app".into()]).is_err());
        }
    }
}
