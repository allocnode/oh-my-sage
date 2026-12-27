fn main() {
    // Rebuild the Windows resource even if only the icon changed.
    println!("cargo:rerun-if-changed=icons");
    tauri_build::build();
}
