fn main() {
    let source = "../windows-shell/AppxManifest.xml";
    println!("cargo:rerun-if-changed={source}");
    let xml = std::fs::read_to_string(source).unwrap();
    let document = roxmltree::Document::parse(&xml).unwrap();
    let identity = document
        .descendants()
        .find(|n| n.has_tag_name("Identity"))
        .unwrap();
    for field in ["Name", "Publisher", "Version"] {
        println!(
            "cargo:rustc-env=PACKAGE_{}={}",
            field.to_ascii_uppercase(),
            identity.attribute(field).unwrap()
        );
    }
}
