//! 同梱フォント（Noto Sans JP WOFF2 等）の存在を検出し、
//! `include_bytes!` 用のコンパイル時環境変数と cfg フラグを設定する。

use std::env;
use std::path::PathBuf;

const BUNDLED_CANDIDATES: &[&str] = &[
    "assets/fonts/NotoSansJP-Medium.woff2",
    "assets/fonts/NotoSansJP-Regular.woff2",
    "assets/fonts/NotoSansJP.woff2",
    "assets/fonts/NotoSansJP-Medium.ttf",
    "assets/fonts/NotoSansJP-Regular.ttf",
];

fn main() {
    println!("cargo::rustc-check-cfg=cfg(toolkit_vr_has_bundled_font)");
    println!("cargo::rerun-if-changed=assets/fonts");

    for rel in BUNDLED_CANDIDATES {
        println!("cargo::rerun-if-changed={rel}");
    }

    if env::var_os("CARGO_FEATURE_BUNDLED_FONT").is_none() {
        return;
    }

    let Ok(manifest_dir) = env::var("CARGO_MANIFEST_DIR") else {
        return;
    };
    let root = PathBuf::from(manifest_dir);

    for rel in BUNDLED_CANDIDATES {
        let abs = root.join(rel);
        if abs.is_file() && abs.metadata().is_ok_and(|m| m.len() > 0) {
            let font_path = abs.display();
            println!("cargo::rustc-cfg=toolkit_vr_has_bundled_font");
            println!("cargo::rustc-env=TOOLKIT_VR_BUNDLED_FONT_PATH={font_path}");
            break;
        }
    }
}
