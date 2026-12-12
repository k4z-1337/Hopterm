#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use image::codecs::ico::{IcoEncoder, IcoFrame};
    use image::imageops::{FilterType::Lanczos3, resize};
    use std::{env, fs::File, path::PathBuf};

    // Cargo builds this script for the host. Only native Windows builds need RC.
    if env::var("CARGO_CFG_TARGET_OS")? != "windows" {
        return Ok(());
    }

    const SOURCE: &str = "../../design/hopterm.png";
    println!("cargo:rerun-if-changed={SOURCE}");
    let icon = PathBuf::from(env::var("OUT_DIR")?).join("hopterm.ico");
    let source = image::open(SOURCE)?.into_rgba8();
    let base = resize(&source, 256, 256, Lanczos3);
    let mut frames = Vec::new();
    for size in [16, 20, 24, 32, 40, 48, 64, 96, 128, 256] {
        let pixels = resize(&base, size, size, Lanczos3);
        frames.push(IcoFrame::as_png(
            &pixels,
            size,
            size,
            image::ExtendedColorType::Rgba8,
        )?);
    }
    IcoEncoder::new(File::create(&icon)?).encode_images(&frames)?;
    winresource::WindowsResource::new()
        .set_icon(&icon.to_string_lossy())
        .set("ProductName", "HopTerm")
        .set("FileDescription", "HopTerm")
        .set("OriginalFilename", "hopterm.exe")
        .compile()?;
    Ok(())
}

#[cfg(not(windows))]
fn main() {}
