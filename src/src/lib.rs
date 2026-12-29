//! XDowloader 核心库（跨平台：Android / Linux / Windows 共用）。
//!
//! 模块边界：
//! - `net`      HTTP/1.1 + TLS + CookieJar（纯 Rust，无平台依赖）
//! - `pan`      网盘链接识别与解析（夸克 / UC / 百度 / 123 / 迅雷 / 蓝奏云 / 蓝奏优享）
//! - `github`   GitHub 资源解析与镜像测速 / 回退
//! - `download` 多连接分片下载引擎（断点续传 / 动态分块 / 失败重试 / 直链刷新）
//! - `task`     任务模型、队列、事件推送
//! - `update`   更新检查（内置 GitHub 索引 + 镜像源下载器）
//! - `api`      JSON 命令协议（WebUI / Android 桥 / CLI 共用同一套方法）

pub mod api;
pub mod core;
pub mod download;
pub mod github;
pub mod net;
pub mod pan;
pub mod task;
pub mod update;
pub mod util;

pub const APP_NAME: &str = "XDowloader";
pub const APP_AUTHOR: &str = "Analytical_CN";

pub fn version() -> &'static str {
    // 发版链构建时由 build.rs 注入 XD_BUILD_VERSION（与 APK versionName 一致）；
    // 本地直接 cargo build 时回退 Cargo.toml 版本。
    match option_env!("XD_BUILD_VERSION") {
        Some(v) if !v.is_empty() => v,
        _ => env!("CARGO_PKG_VERSION"),
    }
}
