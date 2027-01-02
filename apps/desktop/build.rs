fn main() {
    println!("cargo:rerun-if-changed=aster.rc");
    println!("cargo:rerun-if-changed=../../resources/aster.ico");
    embed_resource::compile("aster.rc", embed_resource::NONE)
        .manifest_optional()
        .expect("embed the Windows application icon");
}
