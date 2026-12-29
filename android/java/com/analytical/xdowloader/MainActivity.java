package com.analytical.xdowloader;

import android.app.Activity;
import android.content.Intent;
import android.graphics.Color;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Environment;
import android.provider.Settings;
import android.util.Log;
import android.view.ViewGroup;
import android.view.WindowInsets;
import android.webkit.ConsoleMessage;
import android.webkit.WebChromeClient;
import android.webkit.WebResourceRequest;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.FrameLayout;
import android.widget.Toast;

import com.analytical.xdowloader.core.CoreClient;

import org.json.JSONObject;

import java.io.File;
import java.util.ArrayList;
import java.util.List;

/**
 * 单 Activity 全屏 WebView：加载 assets/web 的 CSS WebUI，通过 Bridge(window.XD) 与
 * Rust 核心进程（CoreClient，JSONL 管道）通信；内置 WebView 登录页由 LoginActivity 承担。
 */
public class MainActivity extends Activity implements CoreClient.Listener {
    private static final int REQ_LOGIN = 1001;
    private static final int REQ_NOTIFY = 1002;
    private static final int REQ_SILENT_LOGIN = 1003;

    private WebView web;
    private CoreClient core;
    private boolean pageReady = false;
    private final List<String> pendingJs = new ArrayList<>();
    private String versionName = "0";
    private boolean storageGranted = false;
    private String downloadDir = "";
    private String pendingLoginPan = "";
    private boolean waitingLogin = false;
    private String pendingSilentPan = "";
    private boolean waitingSilent = false;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        try {
            versionName = getPackageManager().getPackageInfo(getPackageName(), 0).versionName;
        } catch (Throwable ignored) {
        }
        refreshStorageState();
        core = CoreClient.get();
        core.attach(this, this);
        core.setDownloadDir(downloadDir);
        core.ensureStarted();

        // 前台服务保活（下载期间）
        try {
            Intent svc = new Intent(this, DownloadService.class);
            if (Build.VERSION.SDK_INT >= 26) startForegroundService(svc);
            else startService(svc);
        } catch (Throwable t) {
            Log.w("XD", "startForegroundService failed", t);
        }
        if (Build.VERSION.SDK_INT >= 33) {
            try {
                if (checkSelfPermission("android.permission.POST_NOTIFICATIONS") != android.content.pm.PackageManager.PERMISSION_GRANTED) {
                    requestPermissions(new String[]{"android.permission.POST_NOTIFICATIONS"}, REQ_NOTIFY);
                }
            } catch (Throwable ignored) {
            }
        }

        FrameLayout root = new FrameLayout(this);
        root.setBackgroundColor(Color.parseColor("#0B1220"));
        web = new WebView(this);
        web.setBackgroundColor(Color.parseColor("#0B1220"));
        root.addView(web, new FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));
        // Android 15+ 强制 edge-to-edge：给根布局加系统栏/挖孔内边距，避免 WebUI 顶栏被状态栏遮挡
        root.setOnApplyWindowInsetsListener((v, insets) -> {
            int top;
            int bottom;
            if (Build.VERSION.SDK_INT >= 30) {
                android.graphics.Insets bars = insets.getInsets(WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout());
                top = bars.top;
                bottom = bars.bottom;
            } else {
                top = insets.getSystemWindowInsetTop();
                bottom = insets.getSystemWindowInsetBottom();
            }
            v.setPadding(0, top, 0, bottom);
            return insets;
        });
        root.requestApplyInsets();
        setContentView(root);

        WebSettings s = web.getSettings();
        s.setJavaScriptEnabled(true);
        s.setDomStorageEnabled(true);
        s.setDatabaseEnabled(true);
        s.setAllowFileAccess(true);
        s.setAllowContentAccess(true);
        s.setLoadsImagesAutomatically(true);
        s.setMediaPlaybackRequiresUserGesture(false);
        s.setMixedContentMode(WebSettings.MIXED_CONTENT_ALWAYS_ALLOW);
        s.setCacheMode(WebSettings.LOAD_DEFAULT);
        s.setUserAgentString(s.getUserAgentString() + " XDowloader/" + versionName);
        web.setWebContentsDebuggingEnabled(false);
        web.addJavascriptInterface(new Bridge(this), "XD");

        web.setWebViewClient(new WebViewClient() {
            @Override
            public void onPageFinished(WebView view, String url) {
                pageReady = true;
                flushJs();
            }

            @Override
            public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) {
                Uri u = request.getUrl();
                if (u != null && "file".equals(u.getScheme())) return false;
                // 页面里的外链用系统浏览器打开
                try {
                    startActivity(new Intent(Intent.ACTION_VIEW, u));
                } catch (Throwable ignored) {
                }
                return true;
            }
        });
        web.setWebChromeClient(new WebChromeClient() {
            @Override
            public boolean onConsoleMessage(ConsoleMessage m) {
                Log.d("XDWeb", m.message() + " @" + m.lineNumber());
                return true;
            }
        });
        web.loadUrl("file:///android_asset/web/index.html");
        handleIntent(getIntent());
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        handleIntent(intent);
    }

    private void handleIntent(Intent intent) {
        if (intent == null) return;
        if (Intent.ACTION_SEND.equals(intent.getAction())) {
            String text = intent.getStringExtra(Intent.EXTRA_TEXT);
            if (text != null && !text.trim().isEmpty()) {
                final String t = text.trim();
                dispatchJs("window.__xdOnShare && window.__xdOnShare(" + JSONObject.quote(t) + ")");
            }
        }
    }

    /* ---------------- 存储状态 ---------------- */

    private void refreshStorageState() {
        // Android 11+ 才支持「所有文件访问」；更低版本直接使用应用专属外部目录（免权限）
        boolean granted = Build.VERSION.SDK_INT >= 30 && Environment.isExternalStorageManager();
        storageGranted = granted;
        String dir;
        if (granted) {
            dir = Environment.getExternalStorageDirectory().getAbsolutePath() + "/Download/XDowloader";
        } else {
            File ext = getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS);
            if (ext == null) ext = new File(getFilesDir(), "downloads");
            dir = ext.getAbsolutePath() + "/XDowloader";
        }
        downloadDir = dir;
        try {
            new File(dir).mkdirs();
        } catch (Throwable ignored) {
        }
        if (core != null) core.setDownloadDir(downloadDir);
    }

    /** 用系统「其他应用」打开已下载文件：只包装 content:// URI + MIME，交给系统挑选打开方式，不自己做解析。 */
    public void openDownloadedFile(String path) {
        runOnUiThread(() -> {
            try {
                if (path == null || path.trim().isEmpty()) {
                    Toast.makeText(this, "没有文件路径", Toast.LENGTH_SHORT).show();
                    return;
                }
                File f = new File(path.trim());
                if (!f.isFile()) {
                    Toast.makeText(this, "文件不存在（可能已被删除或移动）", Toast.LENGTH_LONG).show();
                    return;
                }
                Uri uri = DownloadFileProvider.uriFor(f);
                String mime = getContentResolver().getType(uri);
                if (mime == null || mime.isEmpty()) mime = "*/*";
                Intent view = new Intent(Intent.ACTION_VIEW);
                view.setDataAndType(uri, mime);
                view.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_ACTIVITY_NEW_TASK);
                // ClipData 带上 URI，确保权限随 chooser 传递给最终接收应用（较老 Android 版本更稳）
                view.setClipData(android.content.ClipData.newRawUri("", uri));
                Intent chooser = Intent.createChooser(view, "用其他应用打开");
                chooser.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
                startActivity(chooser);
            } catch (android.content.ActivityNotFoundException e) {
                Toast.makeText(this, "没有可用于打开此文件的应用", Toast.LENGTH_LONG).show();
            } catch (Throwable t) {
                Log.w("XD", "openDownloadedFile failed", t);
                Toast.makeText(this, "打开失败：" + t.getMessage(), Toast.LENGTH_LONG).show();
            }
        });
    }

    public void openStorageSettings() {
        runOnUiThread(() -> {
            try {
                Intent i = new Intent(Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION);
                i.setData(Uri.parse("package:" + getPackageName()));
                startActivity(i);
            } catch (Throwable t) {
                try {
                    startActivity(new Intent(Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION));
                } catch (Throwable t2) {
                    Toast.makeText(this, "无法打开授权页，请在系统设置中授予「所有文件访问权限」", Toast.LENGTH_LONG).show();
                }
            }
        });
    }

    /* ---------------- 支持开发者 ---------------- */

    /** 把 assets 里的微信支付收款码写入系统相册（API 29+ 走 MediaStore，无需存储权限）。 */
    public void saveSupportQr() {
        runOnUiThread(() -> {
            if (Build.VERSION.SDK_INT < 29) {
                Toast.makeText(this, "当前系统请截图后在微信「扫一扫 → 相册」中识别", Toast.LENGTH_LONG).show();
                return;
            }
            try (java.io.InputStream in = getAssets().open("web/assets/support-wechat.jpg")) {
                android.content.ContentValues v = new android.content.ContentValues();
                v.put(android.provider.MediaStore.Images.Media.DISPLAY_NAME, "xdowloader-support-wechat.jpg");
                v.put(android.provider.MediaStore.Images.Media.MIME_TYPE, "image/jpeg");
                v.put(android.provider.MediaStore.Images.Media.RELATIVE_PATH,
                        Environment.DIRECTORY_PICTURES + "/XDowloader");
                v.put(android.provider.MediaStore.Images.Media.IS_PENDING, 1);
                Uri uri = getContentResolver().insert(
                        android.provider.MediaStore.Images.Media.EXTERNAL_CONTENT_URI, v);
                if (uri == null) throw new java.io.IOException("insert failed");
                try (java.io.OutputStream out = getContentResolver().openOutputStream(uri)) {
                    if (out == null) throw new java.io.IOException("open stream failed");
                    byte[] buf = new byte[8192];
                    int n;
                    while ((n = in.read(buf)) > 0) out.write(buf, 0, n);
                }
                android.content.ContentValues done = new android.content.ContentValues();
                done.put(android.provider.MediaStore.Images.Media.IS_PENDING, 0);
                getContentResolver().update(uri, done, null, null);
                Toast.makeText(this, "已保存到相册，可在微信「扫一扫 → 相册」中识别", Toast.LENGTH_LONG).show();
            } catch (Throwable t) {
                Log.w("XD", "saveSupportQr failed", t);
                Toast.makeText(this, "保存失败，请截图后在微信「扫一扫 → 相册」中识别", Toast.LENGTH_LONG).show();
            }
        });
    }

    /* ---------------- 登录 ---------------- */

    public void openLogin(String pan, String url) {
        pendingLoginPan = pan == null ? "" : pan;
        waitingLogin = true;
        runOnUiThread(() -> {
            try {
                Intent i = new Intent(this, LoginActivity.class);
                i.putExtra("pan", pendingLoginPan);
                i.putExtra("url", url);
                startActivityForResult(i, REQ_LOGIN);
            } catch (Throwable t) {
                Toast.makeText(this, "无法打开登录页: " + t.getMessage(), Toast.LENGTH_LONG).show();
            }
        });
    }

    /** 静默刷新登录态：透明 1x1 WebView 加载网盘页，自动抓最新 Cookie/令牌后返回，无用户交互。 */
    public void startSilentLogin(String pan, String url) {
        pendingSilentPan = pan == null ? "" : pan;
        waitingSilent = true;
        runOnUiThread(() -> {
            try {
                Intent i = new Intent(this, LoginActivity.class);
                i.putExtra("pan", pendingSilentPan);
                i.putExtra("url", url);
                i.putExtra("silent", true);
                startActivityForResult(i, REQ_SILENT_LOGIN);
            } catch (Throwable t) {
                waitingSilent = false;
                dispatchJs("window.__xdOnEvent && window.__xdOnEvent('login.refreshed', {\"pan\":" + JSONObject.quote(pendingSilentPan) + ",\"ok\":false})");
            }
        });
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        // 仅当确实从 openLogin 打开了登录页才通知前端（避免系统权限等其它 activity 结果误触发）
        if (requestCode == REQ_LOGIN && waitingLogin) {
            waitingLogin = false;
            dispatchJs("window.__xdOnEvent && window.__xdOnEvent('login.finished', " + JSONObject.quote(pendingLoginPan) + ")");
        }
        if (requestCode == REQ_SILENT_LOGIN && waitingSilent) {
            waitingSilent = false;
            boolean ok = resultCode == RESULT_OK;
            dispatchJs("window.__xdOnEvent && window.__xdOnEvent('login.refreshed', {\"pan\":" + JSONObject.quote(pendingSilentPan) + ",\"ok\":" + (ok ? "true" : "false") + "})");
        }
    }

    public String deviceInfoJson() {
        JSONObject o = new JSONObject();
        try {
            o.put("version", versionName);
            o.put("sdk", Build.VERSION.SDK_INT);
            o.put("storageGranted", storageGranted);
            o.put("downloadDir", downloadDir);
            o.put("coreRunning", core != null && core.isRunning());
            o.put("coreBinary", CoreClient.binary(this).getAbsolutePath());
        } catch (Throwable ignored) {
        }
        return o.toString();
    }

    /* ---------------- JS 通道 ---------------- */

    private void dispatchJs(String js) {
        if (js == null) return;
        if (pageReady && web != null) {
            web.evaluateJavascript(js, null);
        } else {
            pendingJs.add(js);
        }
    }

    private void flushJs() {
        if (!pageReady || web == null) return;
        for (String js : pendingJs) {
            web.evaluateJavascript(js, null);
        }
        pendingJs.clear();
    }

    @Override
    public void onLine(String line) {
        dispatchJs("window.__xdOnLine && window.__xdOnLine(" + JSONObject.quote(line) + ")");
    }

    @Override
    public void onExit(int code) {
        Log.w("XD", "core exited: " + code);
        dispatchJs("window.__xdOnEvent && window.__xdOnEvent('core.exit', " + code + ")");
        // 自动拉起（CoreClient 内有限频）
        if (web != null) {
            web.postDelayed(() -> {
                if (!isFinishing()) {
                    core.ensureStarted();
                    dispatchJs("window.__xdOnEvent && window.__xdOnEvent('core.restarted', 0)");
                }
            }, 800);
        }
    }

    /* ---------------- 生命周期 ---------------- */

    @Override
    protected void onResume() {
        super.onResume();
        boolean before = storageGranted;
        refreshStorageState();
        if (!before && storageGranted) {
            Toast.makeText(this, "已获得存储权限，下载目录切换到公共 Download/XDowloader", Toast.LENGTH_LONG).show();
        }
        dispatchJs("window.__xdOnEvent && window.__xdOnEvent('app.resume', " + JSONObject.quote(deviceInfoJson()) + ")");
    }

    @Override
    public void onBackPressed() {
        if (web != null) {
            web.evaluateJavascript("(window.__xdBack ? window.__xdBack() : false)", value -> {
                if (!"true".equals(value)) {
                    // 退到后台而不是销毁：保留前台服务继续下载
                    moveTaskToBack(true);
                }
            });
        } else {
            super.onBackPressed();
        }
    }

    @Override
    protected void onDestroy() {
        if (isFinishing()) {
            try {
                stopService(new Intent(this, DownloadService.class));
            } catch (Throwable ignored) {
            }
            if (core != null) core.shutdown();
        }
        super.onDestroy();
    }
}
