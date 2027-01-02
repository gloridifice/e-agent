fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("ios") {
        println!("cargo:rerun-if-changed=src/picker.m");
        println!("cargo:rerun-if-changed=src/discovery.m");
        println!("cargo:rustc-link-lib=framework=Network");
        println!("cargo:rustc-link-lib=framework=UniformTypeIdentifiers");
        println!("cargo:rustc-link-lib=framework=PhotosUI");
        cc::Build::new()
            .file("src/picker.m")
            .file("src/discovery.m")
            .flag("-fobjc-arc")
            .compile("mobile_platform");
    }
}
