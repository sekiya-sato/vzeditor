//! Windows 向けでは exe にアイコン（`assets/vzeditor.ico`）を埋め込む。
//! ビルド日時 `VZ_BUILD_AT`（例: 2026/11/24 12:00、ローカル時刻）を埋め込み、main.rs が About 用に vz-ui へ渡す。
//! 埋め込み先は小さい main.rs だけなので、再実行しても vz-ui は再コンパイルしない。

fn main() {
    let now = chrono::Local::now();
    println!(
        "cargo:rustc-env=VZ_BUILD_AT={}",
        now.format("%Y/%m/%d %H:%M")
    );
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/vzeditor.ico");
    // ソースが変わってビルドし直したときにビルド日時を更新する（テスト・ベンチは除く）
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-changed=src");
    for entry in std::fs::read_dir("crates").into_iter().flatten().flatten() {
        let path = entry.path();
        println!(
            "cargo:rerun-if-changed={}",
            path.join("Cargo.toml").display()
        );
        println!("cargo:rerun-if-changed={}", path.join("src").display());
    }

    // ホストではなくビルド対象の OS で判定する（Windows 上の Linux 向け check では埋め込まない）
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/vzeditor.ico");
        res.compile().expect("exe へのアイコン埋め込みに失敗");
    }
}
