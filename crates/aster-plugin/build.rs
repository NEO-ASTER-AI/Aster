fn main() {
    println!("cargo:rerun-if-changed=quote.wat");
    let output = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    std::fs::write(
        output.join("quote.wasm"),
        wat::parse_file("quote.wat").unwrap(),
    )
    .unwrap();
}
