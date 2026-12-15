#[cfg(target_os = "macos")]
fn main() {
    cc::Build::new()
        .file("src/ocr_vision.m")
        .flag("-fobjc-arc")
        .flag("-mmacosx-version-min=11.0")
        .flag_if_supported("-Wno-deprecated-declarations")
        .compile("ocr_vision");
    for framework in [
        "Vision",
        "CoreGraphics",
        "ImageIO",
        "Foundation",
        "CoreFoundation",
    ] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
    println!("cargo:rerun-if-changed=src/ocr_vision.m");
}

#[cfg(not(target_os = "macos"))]
fn main() {}
