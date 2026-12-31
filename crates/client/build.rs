fn main() {
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap();
    if matches!(os.as_str(), "windows" | "macos") {
        let release: serde_json::Value = serde_json::from_str(include_str!("mpv.json")).unwrap();
        let version = release["version"].as_str().unwrap();
        let build = release[&os]["build"].as_str().unwrap();
        let checksum = release[&os]["sha256"].as_str().unwrap();
        println!("cargo:rustc-env=MPV_URL=https://github.com/mpv-player/mpv/releases/download/v{version}/mpv-v{version}-{build}.zip");
        println!("cargo:rustc-env=MPV_SHA256={checksum}");
    }

    let config = slint_build::CompilerConfiguration::new()
        .embed_resources(slint_build::EmbedResourcesKind::EmbedFiles);
    slint_build::compile_with_config("ui/main.slint", config).unwrap();
}
