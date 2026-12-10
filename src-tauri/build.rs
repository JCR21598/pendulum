fn main() {
    // Declaring the app's commands makes Tauri's ACL deny any command that a capability doesn't grant.
    let attributes =
        tauri_build::Attributes::new().app_manifest(tauri_build::AppManifest::new().commands(&["core_call"]));
    tauri_build::try_build(attributes).expect("tauri build script failed");
}
