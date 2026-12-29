package com.analytical.xdowloader;

import android.webkit.JavascriptInterface;
import android.widget.Toast;

import com.analytical.xdowloader.core.CoreClient;

/** WebView 暴露给前端的最小原生桥（window.XD）。所有核心逻辑走 CoreClient 的 JSONL 协议。 */
public final class Bridge {
    private final MainActivity act;

    Bridge(MainActivity a) {
        this.act = a;
    }

    /** 发送核心请求：id 由前端生成，应答/事件通过 window.__xdOnLine 回到前端。 */
    @JavascriptInterface
    public void send(String id, String method, String paramsJson) {
        CoreClient.get().request(id, method, paramsJson);
    }

    /** 打开内置 WebView 登录某网盘（pan 为 quark/uc/baidu/123/xunlei/lanzou/ilanzou）。 */
    @JavascriptInterface
    public void openLogin(String pan, String url) {
        act.openLogin(pan, url);
    }

    /** 静默刷新某网盘登录态：隐藏 WebView 加载网盘页自动重抓 Cookie/令牌（无用户交互）。 */
    @JavascriptInterface
    public void refreshLogin(String pan, String url) {
        act.startSilentLogin(pan, url);
    }

    /** 用系统其他应用打开已下载文件（content:// + ACTION_VIEW，由系统选择打开方式）。 */
    @JavascriptInterface
    public void openFile(String path) {
        act.openDownloadedFile(path);
    }

    /** 设备与存储状态：{version, platform, sdk, storageGranted, downloadDir, coreRunning, appVersion} */
    @JavascriptInterface
    public String deviceInfo() {
        return act.deviceInfoJson();
    }

    /** 打开系统「所有文件访问权限」授权页（用于把文件保存到公共 Download/XDowloader）。 */
    @JavascriptInterface
    public void openStorageSettings() {
        act.openStorageSettings();
    }

    @JavascriptInterface
    public void toast(String msg) {
        act.runOnUiThread(() -> Toast.makeText(act, msg == null ? "" : msg, Toast.LENGTH_SHORT).show());
    }

    /** 把支持开发者收款码保存到系统相册（Pictures/XDowloader），方便在微信「扫一扫 → 相册」中识别。 */
    @JavascriptInterface
    public void saveSupportQr() {
        act.saveSupportQr();
    }

    /** 退到后台（保持前台服务与核心进程继续下载）。 */
    @JavascriptInterface
    public void moveToBack() {
        act.runOnUiThread(() -> act.moveTaskToBack(true));
    }
}
