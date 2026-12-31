[Documentation](../docs/README.md)

# File-manager integrations

These optional native components add **Edit with Fragile Notepad** to the
platform's file manager. Each launches the separately installed editor with
`--` followed by the selected file paths. Selections must contain between 1 and
4,096 files.

## Build and installation

Only the [Windows installer](../docs/development/packaging.md#windows-x64)
includes an optional file-manager component.

| Platform | Component | Installation guide |
| --- | --- | --- |
| Windows | Explorer command DLL for the classic menu or Windows 11 main menu | [Windows Explorer](windows-shell/README.md) |
| Linux | Nautilus API 4 extension and Dolphin service menu | [Linux file managers](linux-shell/README.md) |
| macOS | Finder Services bundle | [macOS Finder](macos-shell/README.md) |

For manual installation, install the [editor](../docs/development/building.md)
first and keep it at a stable path.
