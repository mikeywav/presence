// Nimmt assets/icon.png und erzeugt daraus automatisch:
//  - icon.ico (wird in die presence.exe eingebettet: Explorer, Taskleiste, Autostart)
//  - icon_32.rgba / icon_64.rgba (Tray- und Fenster-Icon)
// Eigenes Icon = einfach assets/icon.png ersetzen und neu bauen.

use image::codecs::ico::{IcoEncoder, IcoFrame};
use image::imageops::FilterType;
use image::{ExtendedColorType, ImageEncoder};
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.png");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());

    let src = image::open("assets/icon.png")
        .expect("assets/icon.png fehlt oder ist kein gültiges PNG");
    let resized = |n: u32| src.resize_exact(n, n, FilterType::Lanczos3).to_rgba8();

    // Rohdaten für Tray + Fenster
    for n in [32u32, 64] {
        std::fs::write(out.join(format!("icon_{n}.rgba")), resized(n).as_raw()).unwrap();
    }

    // .ico mit mehreren Größen für die exe
    let frames: Vec<IcoFrame> = [16u32, 24, 32, 48, 64, 128, 256]
        .iter()
        .map(|&n| {
            let mut png = Vec::new();
            image::codecs::png::PngEncoder::new(&mut png)
                .write_image(&resized(n), n, n, ExtendedColorType::Rgba8)
                .unwrap();
            IcoFrame::with_encoded(png, n, n, ExtendedColorType::Rgba8).unwrap()
        })
        .collect();
    let ico_path = out.join("icon.ico");
    IcoEncoder::new(std::fs::File::create(&ico_path).unwrap())
        .encode_images(&frames)
        .unwrap();

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon(ico_path.to_str().unwrap());
        res.set("ProductName", "Presence");
        res.set("FileDescription", "Presence – Custom Discord Game Status by mikey.wav");
        res.set("CompanyName", "mikey.wav");
        res.set("LegalCopyright", "mikey.wav – Discord @mikey.wav – github.com/mikeywav");
        res.compile().expect("Icon konnte nicht eingebettet werden");
    }
}
