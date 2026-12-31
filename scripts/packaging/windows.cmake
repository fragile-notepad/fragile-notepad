if(NOT EXISTS "${FRAGILE_BINARY}" OR IS_DIRECTORY "${FRAGILE_BINARY}")
    message(FATAL_ERROR "Missing release executable: ${FRAGILE_BINARY}")
endif()
set(app_icon "${FRAGILE_REPO_ROOT}/target/app-icons/app.ico")
if(NOT EXISTS "${app_icon}")
    message(FATAL_ERROR "Missing application icon. Run scripts/generate_icon_assets.ps1 first.")
endif()

install(PROGRAMS "${FRAGILE_BINARY}" DESTINATION . RENAME fragile-notepad.exe)
fragile_install_notices(.)

set(CPACK_GENERATOR NSIS)
# CPack's stock script requests elevation before it can ask who to install for.
set(CPACK_MODULE_PATH "${CMAKE_CURRENT_LIST_DIR}/windows")
file(TO_NATIVE_PATH "${CPACK_MODULE_PATH}" CPACK_FRAGILE_NSIS_DIR)
set(CPACK_PACKAGE_INSTALL_DIRECTORY "Fragile Notepad")
file(TO_NATIVE_PATH "${app_icon}" CPACK_NSIS_MUI_ICON)
file(TO_NATIVE_PATH "${CPACK_RESOURCE_FILE_LICENSE}" CPACK_FRAGILE_LICENSE)

# Keep optional files out of CPack's unconditional install and delete lists.
set(FRAGILE_SHELL_DLL "${FRAGILE_REPO_ROOT}/target/windows-shell/release/fragile_notepad_shell.dll")
if(NOT EXISTS "${FRAGILE_SHELL_DLL}" OR IS_DIRECTORY "${FRAGILE_SHELL_DLL}")
    message(FATAL_ERROR "Missing Explorer DLL: ${FRAGILE_SHELL_DLL}. Build components/windows-shell first.")
endif()
file(TO_NATIVE_PATH "${FRAGILE_SHELL_DLL}" CPACK_FRAGILE_SHELL_DLL)

set(FRAGILE_DEPLOY "${FRAGILE_REPO_ROOT}/target/windows-shell/release/fragile-shell-deploy.exe")
if(NOT EXISTS "${FRAGILE_DEPLOY}" OR IS_DIRECTORY "${FRAGILE_DEPLOY}")
    message(FATAL_ERROR "Missing Explorer deployment tool: ${FRAGILE_DEPLOY}. Run build-windows.ps1 first.")
endif()
file(TO_NATIVE_PATH "${FRAGILE_DEPLOY}" CPACK_FRAGILE_DEPLOY)

set(file_icons "${FRAGILE_REPO_ROOT}/target/file-type-icons/windows")
file(READ "${FRAGILE_REPO_ROOT}/assets/icons/file-types/catalog.json" file_types)
string(JSON type_count LENGTH "${file_types}")
math(EXPR last_type "${type_count} - 1")

# Register each type with its own icon. Windows lets the user choose these
# associations through Open With or Default Apps after installation.
set(CPACK_NSIS_EXTRA_INSTALL_COMMANDS [=[
  SetRegView 64
  WriteRegStr SHCTX "Software\RegisteredApplications" "Fragile Notepad" "Software\FragileNotepad\Capabilities"
  WriteRegStr SHCTX "Software\FragileNotepad\Capabilities" "ApplicationName" "Fragile Notepad"
  WriteRegStr SHCTX "Software\FragileNotepad\Capabilities" "ApplicationDescription" "Text editor for notes and source files"
  WriteRegStr SHCTX "Software\FragileNotepad\Capabilities" "ApplicationIcon" '$\"$INSTDIR\fragile-notepad.exe$\",0'
]=])
set(CPACK_NSIS_EXTRA_UNINSTALL_COMMANDS [=[
  SetRegView 64
  DeleteRegValue SHCTX "Software\RegisteredApplications" "Fragile Notepad"
  DeleteRegKey SHCTX "Software\FragileNotepad\Capabilities"
  DeleteRegKey /ifempty SHCTX "Software\FragileNotepad"
]=])
foreach(type_index RANGE 0 ${last_type})
    string(JSON type_id GET "${file_types}" ${type_index} id)
    string(JSON type_name GET "${file_types}" ${type_index} name)
    set(type_icon "${file_icons}/${type_id}.ico")
    if(NOT EXISTS "${type_icon}")
        message(FATAL_ERROR "Missing file-type icon: ${type_icon}. Run scripts/generate_file_type_icons.py first.")
    endif()
    install(FILES "${type_icon}" DESTINATION file-type-icons)

    set(type_commands [=[
  WriteRegStr SHCTX "Software\Classes\FragileNotepad.@type_id@" "" "@type_name@ file"
  WriteRegStr SHCTX "Software\Classes\FragileNotepad.@type_id@\DefaultIcon" "" '$\"$INSTDIR\file-type-icons\@type_id@.ico$\",0'
  WriteRegStr SHCTX "Software\Classes\FragileNotepad.@type_id@\shell\open\command" "" '$\"$INSTDIR\fragile-notepad.exe$\" -- $\"%1$\"'
]=])
    string(CONFIGURE "${type_commands}" type_commands @ONLY)
    string(APPEND CPACK_NSIS_EXTRA_INSTALL_COMMANDS "${type_commands}")
    string(APPEND CPACK_NSIS_EXTRA_UNINSTALL_COMMANDS
        "  DeleteRegKey SHCTX \"Software\\Classes\\FragileNotepad.${type_id}\"\n")

    string(JSON extension_count LENGTH "${file_types}" ${type_index} extensions)
    if(extension_count GREATER 0)
        math(EXPR last_extension "${extension_count} - 1")
        foreach(extension_index RANGE 0 ${last_extension})
            string(JSON extension GET "${file_types}" ${type_index} extensions ${extension_index})
            set(extension_commands [=[
  WriteRegStr SHCTX "Software\Classes\@extension@\OpenWithProgids" "FragileNotepad.@type_id@" ""
  WriteRegStr SHCTX "Software\FragileNotepad\Capabilities\FileAssociations" "@extension@" "FragileNotepad.@type_id@"
]=])
            string(CONFIGURE "${extension_commands}" extension_commands @ONLY)
            string(APPEND CPACK_NSIS_EXTRA_INSTALL_COMMANDS "${extension_commands}")
            string(APPEND CPACK_NSIS_EXTRA_UNINSTALL_COMMANDS
                "  DeleteRegValue SHCTX \"Software\\Classes\\${extension}\\OpenWithProgids\" \"FragileNotepad.${type_id}\"\n"
                "  DeleteRegKey /ifempty SHCTX \"Software\\Classes\\${extension}\\OpenWithProgids\"\n"
                "  DeleteRegKey /ifempty SHCTX \"Software\\Classes\\${extension}\"\n")
        endforeach()
    endif()
endforeach()
