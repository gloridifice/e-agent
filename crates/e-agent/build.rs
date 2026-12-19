fn main() {
    println!("cargo:rerun-if-changed=assets/e-server.rc");
    println!("cargo:rerun-if-changed=assets/e-server.ico");
    println!("cargo:rerun-if-changed=assets/LICENSE-LUCIDE");
    embed_resource::compile_for("assets/e-server.rc", &["e-server"], embed_resource::NONE)
        .manifest_required()
        .expect("compile the Windows e-server icon");
}
