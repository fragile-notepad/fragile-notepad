fn main() {
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=Cargo.toml");
        println!("cargo:rerun-if-changed=AppxManifest.xml");
        println!("cargo:rerun-if-env-changed=FRAGILE_SHELL_PUBLISHER");
        if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
            // Avoid an editor-only rebuild changing the DLL's PE timestamp.
            println!("cargo:rustc-link-arg-cdylib=/Brepro");
        }

        let manifest = roxmltree::Document::parse(include_str!("AppxManifest.xml"))
            .expect("read Explorer package identity");
        let element = |name: &str| {
            manifest
                .descendants()
                .find(|node| node.has_tag_name(name))
                .unwrap_or_else(|| panic!("missing {name} in AppxManifest.xml"))
        };
        let identity = element("Identity");
        let name = identity.attribute("Name").expect("package name");
        let publisher = identity.attribute("Publisher").expect("package publisher");
        if let Ok(configured) = std::env::var("FRAGILE_SHELL_PUBLISHER") {
            assert_eq!(
                configured, publisher,
                "publisher must match AppxManifest.xml"
            );
        }
        println!("cargo:rustc-env=FRAGILE_SHELL_PACKAGE_NAME={name}");
        println!("cargo:rustc-env=FRAGILE_SHELL_PUBLISHER={publisher}");

        // winresource takes both version fields from this DLL's Cargo package.
        winresource::WindowsResource::new()
            .set_version_info(winresource::VersionInfo::FILETYPE, 2) // VFT_DLL
            .set("ProductName", "Fragile Notepad")
            .set("FileDescription", "Fragile Notepad Explorer Integration")
            .set(
                "CompanyName",
                element("PublisherDisplayName")
                    .text()
                    .expect("publisher display name"),
            )
            .set("OriginalFilename", "fragile_notepad_shell.dll")
            .compile()
            .expect("compile Windows Explorer DLL version information");
    }
}
