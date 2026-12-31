[Documentation](../../docs/README.md) / [File-manager integrations](../README.md)

# Windows Explorer integration

This native DLL adds **Edit with Fragile Notepad** to Explorer for selected files.

## Windows installer

The command is optional and starts unchecked.

| Setup choice | Menu location |
| --- | --- |
| Windows 11, **All users** | Main menu for the account running setup |
| Windows 11, **Just for me** | **Show more options** |
| Windows 10 or Windows Server | Classic menu |

Use a protected local folder such as `%ProgramFiles%\Fragile Notepad` for
the main menu. Setup needs administrator access and permission to trust
a self-signed certificate in `LocalMachine\TrustedPeople` for **all users**.
Setup destroys the private key after signing. This local certificate does
not verify the installer's origin.
Choose **No** to keep the editor without changing trust.

Rerun setup with the same scope to repair the command or clear its checkbox
to remove it. To switch from a machine-wide classic command to the main
menu, remove the classic command first, then rerun setup. Uninstalling the
**All users** copy removes the command for every account.

## Manual installation

### Requirements

- Windows 10 or later.
- Rust and the native build tools described in [Build the application](../../docs/development/building.md).
- An installed `fragile-notepad.exe` in a stable drive or UNC directory.
- A DLL build and registration host matching Explorer's native architecture.
- On Windows 11, an editor with the [package association](#windows-11-package-configuration),
  the corresponding signed and trusted sparse MSIX and its `Assets` files.

### Build and register

1. Build from the repository root on Windows:

   ```powershell
   cargo build --manifest-path components/windows-shell/Cargo.toml --release --locked -j 1 --target-dir target/windows-shell
   ```

   The DLL is written to
   `target/windows-shell/release/fragile_notepad_shell.dll`. If you supply a
   Cargo `--target`, its target name appears before `release/` in that path.

2. Place `fragile_notepad_shell.dll` beside the installed `fragile-notepad.exe`.
   On Windows 11+, prepare the sparse package as described below before
   registration.

3. Invoke the exported `DllRegisterServer` with a host matching the DLL's
   architecture. For example, use the matching `regsvr32.exe`:

   ```powershell
   regsvr32.exe "C:\path\to\installation\fragile_notepad_shell.dll"
   ```

   Registration applies to the current user and requires no elevation. The DLL
   detects the Windows version and selects the registration method. Earlier
   Windows uses `HKCU\Software\Classes` and
   `*\shell\FragileNotepad.Edit`. Windows 11+ deploys the signed sparse package
   and removes this component's classic verb.

## Windows 11 package configuration

The [Windows build](../../docs/development/packaging.md#windows-x64) embeds
the identity from [AppxManifest.xml](AppxManifest.xml) in the installed editor.
If set, `FRAGILE_SHELL_PUBLISHER` must match the XML publisher.

Increase the four-part package version when changing the XML or logos.
The [editor](../../Cargo.toml) and [DLL](Cargo.toml) have independent versions.
Updating either alone reuses the signed package and certificate.

For manual registration, place `FragileNotepad.ShellIntegration.msix` and
`Assets/` beside the DLL. The DLL cannot sign the package or establish trust.

## Remove a manual installation

1. Invoke `DllUnregisterServer` with a matching registration host before removing
   the installed files:

   ```powershell
   regsvr32.exe /u "C:\path\to\installation\fragile_notepad_shell.dll"
   ```

2. Remove the DLL and package assets after unregistration succeeds. The
   unregistration routine removes this component's modern package and classic
   registration. Explorer may retain the loaded DLL until sign-out.
