fn main() {
    compile_vector_icons();
    prepare_file_type_icons();
    prepare_font_profiles();
    println!("cargo:rerun-if-changed=target/app-icons/app.ico");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=Cargo.toml");
        winresource::WindowsResource::new()
            .set_icon("target/app-icons/app.ico")
            .compile()
            .expect("compile Windows icon resource; run scripts/generate_icon_assets.ps1 first");
    }
}

fn prepare_file_type_icons() {
    use std::path::PathBuf;
    use std::process::Command;

    for path in [
        "scripts/prepare_file_type_icons.py",
        "scripts/requirements-assets.txt",
        "assets/icons/file-types/catalog.json",
        "assets/icons/file-types/svg",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
    let root = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("package directory"));
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("build output directory"));
    let python = std::env::var_os("FRAGILE_FONT_PYTHON")
        .unwrap_or_else(|| if cfg!(windows) { "python" } else { "python3" }.into());
    let output = Command::new(&python)
        .arg(root.join("scripts/prepare_file_type_icons.py"))
        .arg("--out-dir")
        .arg(out)
        .current_dir(root)
        .output()
        .unwrap_or_else(|error| panic!("prepare file-type icons with {python:?}: {error}"));
    if !output.status.success() {
        panic!(
            "file-type icon preparation failed; install scripts/requirements-assets.txt:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

fn compile_vector_icons() {
    use std::path::PathBuf;
    use std::process::Command;

    for path in [
        "scripts/compile_vector_icons.py",
        "assets/icons/colored/svg",
        "assets/icons/heroicons/svg",
        "assets/icons/bootstrap/svg",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
    println!("cargo:rerun-if-env-changed=FRAGILE_FONT_PYTHON");
    let root = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("package directory"));
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("build output directory"));
    let python = std::env::var_os("FRAGILE_FONT_PYTHON")
        .unwrap_or_else(|| if cfg!(windows) { "python" } else { "python3" }.into());
    let output = Command::new(&python)
        .arg(root.join("scripts/compile_vector_icons.py"))
        .arg("--out-dir")
        .arg(out)
        .current_dir(root)
        .output()
        .unwrap_or_else(|error| {
            panic!(
                "compile vector icons with {python:?}: {error}; install Python 3 or set FRAGILE_FONT_PYTHON"
            )
        });
    if !output.status.success() {
        panic!(
            "vector icon compilation failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

fn prepare_font_profiles() {
    use std::path::PathBuf;
    use std::process::Command;

    for script in [
        "scripts/prepare_font_profiles.py",
        "scripts/generate_font_profiles.py",
        "scripts/font_families.py",
        "scripts/requirements-font-profiles.txt",
    ] {
        println!("cargo:rerun-if-changed={script}");
    }
    for variable in [
        "FRAGILE_FONT_PYTHON",
        "FRAGILE_FONT_CACHE",
        "FRAGILE_FONT_OFFLINE",
    ] {
        println!("cargo:rerun-if-env-changed={variable}");
    }

    let root = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("package directory"));
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("build output directory"));
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").expect("target platform");
    let python = std::env::var_os("FRAGILE_FONT_PYTHON")
        .unwrap_or_else(|| if cfg!(windows) { "python" } else { "python3" }.into());
    let cache = std::env::var_os("FRAGILE_FONT_CACHE")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target/font-profiles"));
    let output = Command::new(&python)
        .arg(root.join("scripts/prepare_font_profiles.py"))
        .arg("--out-dir")
        .arg(&out)
        .arg("--target-os")
        .arg(&target_os)
        .arg("--cache-dir")
        .arg(cache)
        .current_dir(&root)
        .output()
        .unwrap_or_else(|error| {
            panic!(
                "run font preparation with {python:?}: {error}; install Python 3 or set FRAGILE_FONT_PYTHON"
            )
        });
    if !output.status.success() {
        panic!(
            "font preparation failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    // Follow the installed font inventory as well as the generation scripts.
    // Cached profiles are reused until one of those inputs changes.
    let paths = std::fs::read_to_string(out.join("rerun-paths.txt"))
        .expect("font preparation rerun inputs");
    for path in paths.lines().filter(|path| !path.is_empty()) {
        println!("cargo:rerun-if-changed={path}");
    }

    // Keep downloaded fonts' notices beside the build artifact for distribution.
    let profile = std::env::var("PROFILE").expect("Cargo build profile");
    if let Some(artifact_dir) = artifact_dir_for_notices(&out, &profile) {
        std::fs::copy(
            out.join("FONT-NOTICES.txt"),
            artifact_dir.join("FONT-NOTICES.txt"),
        )
        .expect("copy generated font notices");
    } else {
        panic!(
            "could not locate profile artifact directory for FONT-NOTICES.txt from {}",
            out.display()
        );
    }
}

fn artifact_dir_for_notices(out: &std::path::Path, profile: &str) -> Option<std::path::PathBuf> {
    // Support both legacy (`<profile>/build/<pkg>-<hash>/out`) and Cargo 1.100+
    // (`<profile>/build/<pkg>/<unit>/out`) layouts.
    out.ancestors()
        .find(|dir| {
            dir.file_name().and_then(|name| name.to_str()) == Some("build")
                && dir
                    .parent()
                    .and_then(|parent| parent.file_name())
                    .and_then(|name| name.to_str())
                    == Some(profile)
        })
        .and_then(|dir| dir.parent().map(std::path::Path::to_path_buf))
}
