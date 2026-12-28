//! 链接识别回归：覆盖七家网盘的代表性域名/路径与提取码解析。
use xd_core::pan::{detect, PanKind};

fn kind_of(url: &str) -> Option<(PanKind, String, Option<String>)> {
    detect(url).map(|l| (l.kind, l.share_id, l.passcode))
}

#[test]
fn quark_links() {
    let (k, id, pwd) = kind_of("https://pan.quark.cn/s/9ebacacab108?pwd=ub2F").unwrap();
    assert_eq!(k, PanKind::Quark);
    assert_eq!(id, "9ebacacab108");
    assert_eq!(pwd.as_deref(), Some("ub2F"));
    assert!(detect("https://pan.quark.cn/list").is_none());
}

#[test]
fn uc_links() {
    let (k, id, _) = kind_of("https://drive.uc.cn/s/587e1f2663794?public=1").unwrap();
    assert_eq!(k, PanKind::Uc);
    assert_eq!(id, "587e1f2663794");
    assert_eq!(kind_of("https://fast.uc.cn/s/abc123").unwrap().0, PanKind::Uc);
    assert!(detect("https://pc-api.uc.cn/1/clouddrive").is_none());
}

#[test]
fn baidu_links() {
    let (k, id, pwd) = kind_of("https://pan.baidu.com/s/1mnhIu7tA1ov9qTiFS8AhBw?pwd=e9ms").unwrap();
    assert_eq!(k, PanKind::Baidu);
    assert_eq!(id, "mnhIu7tA1ov9qTiFS8AhBw");
    assert_eq!(pwd.as_deref(), Some("e9ms"));
}

#[test]
fn pan123_links() {
    for url in [
        "https://www.123865.com/s/qEyA-dFi3H?pwd=L2AX",
        "https://www.123pan.com/s/qEyA-dFi3H.html",
        "https://www.123684.com/s/qEyA-dFi3H",
    ] {
        let (k, id, pwd) = kind_of(url).unwrap();
        assert_eq!(k, PanKind::Pan123, "{}", url);
        assert_eq!(id, "qEyA-dFi3H");
        if url.contains("L2AX") {
            assert_eq!(pwd.as_deref(), Some("L2AX"));
        }
    }
}

#[test]
fn xunlei_links() {
    let (k, id, pwd) = kind_of("https://pan.xunlei.com/s/VOnLXAa243w69cQDYnaiDNuWA1?pwd=ryuy").unwrap();
    assert_eq!(k, PanKind::Xunlei);
    assert_eq!(id, "VOnLXAa243w69cQDYnaiDNuWA1");
    assert_eq!(pwd.as_deref(), Some("ryuy"));
    // 含连字符的分享 ID 也必须完整保留
    let (_, id2, _) = kind_of("https://pan.xunlei.com/s/VOsLwB-ROLOB7PBiVeIoU111A1?pwd=79kt").unwrap();
    assert_eq!(id2, "VOsLwB-ROLOB7PBiVeIoU111A1");
}

#[test]
fn lanzou_links() {
    let (k, id, _) = kind_of("https://wwbdm.lanzoub.com/iiRuo4hv1jeh").unwrap();
    assert_eq!(k, PanKind::Lanzou);
    assert_eq!(id, "iiRuo4hv1jeh");
    assert_eq!(kind_of("https://www.lanzoux.com/rjck6").unwrap().0, PanKind::Lanzou);
    // 文件夹分享暂不支持
    assert!(detect("https://wwbdm.lanzoub.com/b0123456789").is_none());
}

#[test]
fn ilanzou_links() {
    let (k, id, _) = kind_of("https://www.ilanzou.com/s/gBXxe5X6").unwrap();
    assert_eq!(k, PanKind::Ilanzou);
    assert_eq!(id, "gBXxe5X6");
}
