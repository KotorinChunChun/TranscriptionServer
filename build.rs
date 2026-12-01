#[path = "src/version.rs"]
mod version;

fn main() {
    println!("cargo:rerun-if-changed=installer/TranscriptionServer.ico");
    println!("cargo:rerun-if-changed=package.json");
    println!("cargo:rerun-if-changed=docs/openapi.json");
    println!("cargo:rerun-if-changed=src/version.rs");
    let package: serde_json::Value =
        serde_json::from_str(include_str!("package.json")).expect("package.json が不正です");
    let product = package["version"].as_str().expect("配布版番号がありません");
    let parts = version::components(product).expect("配布版番号は X.Y.Z または X.Y.Z.N です");
    let cargo = std::env::var("CARGO_PKG_VERSION").expect("Cargoの版番号がありません");
    assert!(
        product == cargo
            || product
                .strip_prefix(&cargo)
                .is_some_and(|suffix| suffix.starts_with('.')),
        "Cargoの版番号は配布版番号の先頭3成分と一致させてください"
    );
    let specification: serde_json::Value =
        serde_json::from_str(include_str!("docs/openapi.json")).expect("OpenAPI定義が不正です");
    assert_eq!(
        specification["info"]["version"].as_str(),
        Some(product),
        "OpenAPIの版番号は配布版番号と一致させてください"
    );
    println!("cargo:rustc-env=TRANSCRIPTION_PRODUCT_VERSION={product}");
    let resource_version = parts
        .into_iter()
        .fold(0_u64, |packed, part| (packed << 16) | u64::from(part));
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("installer/TranscriptionServer.ico")
            .set("ProductName", "TranscriptionServer")
            .set("FileDescription", "TranscriptionServer")
            .set("FileVersion", product)
            .set("ProductVersion", product)
            .set_version_info(winresource::VersionInfo::FILEVERSION, resource_version)
            .set_version_info(winresource::VersionInfo::PRODUCTVERSION, resource_version)
            .compile()
            .expect("Windowsアイコンを埋め込めません");
    }
    #[cfg(not(windows))]
    let _ = resource_version;
}
