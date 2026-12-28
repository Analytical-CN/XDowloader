// 构建脚本：把发版链注入的版本号编译进核心（sys.info / xd --version）。
// 发版链经 XD_VERSION_NAME 注入（如 0.1.9-dev1）；未注入时 lib.rs 回退到 Cargo.toml 的版本。
fn main() {
    println!("cargo:rerun-if-env-changed=XD_VERSION_NAME");
    println!("cargo:rerun-if-changed=build.rs");
    let v = std::env::var("XD_VERSION_NAME").unwrap_or_default();
    let v = v.trim();
    if !v.is_empty() {
        println!("cargo:rustc-env=XD_BUILD_VERSION={}", v);
    }
}
