fn main() {
    println!("cargo:rerun-if-changed=assets/icon.rc");
    println!("cargo:rerun-if-changed=assets/e.ico");
    println!("cargo:rerun-if-changed=assets/grab.cur");
    println!("cargo:rerun-if-changed=assets/grabbing.cur");
    embed_resource::compile("assets/icon.rc", embed_resource::NONE)
        .manifest_required()
        .expect("compile the Windows application icon");
}
