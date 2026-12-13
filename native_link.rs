fn main() {
    println!("cargo:rerun-if-changed=Cargo.toml");
    shader_build::configure_native_link();
}
