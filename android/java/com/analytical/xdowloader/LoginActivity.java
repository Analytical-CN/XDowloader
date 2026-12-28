package com.analytical.xdowloader;

import android.app.Activity;
import android.content.Intent;
import android.graphics.Color;
import android.net.Uri;
import android.os.Bundle;
import android.text.TextUtils;
import android.util.Log;
import android.util.TypedValue;
import android.view.View;
import android.view.ViewGroup;
import android.webkit.CookieManager;
import android.webkit.WebChromeClient;
import android.webkit.WebResourceRequest;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.TextView;
import android.widget.Toast;

import com.analytical.xdowloader.core.CoreClient;

import org.json.JSONArray;
import org.json.JSONObject;

import java.util.LinkedHashMap;
import java.util.Map;

/**
 * 内置网页登录：WebView 打开网盘官网，用户正常登录后点「完成登录」，
 * 把 CookieManager 中该域名下的 Cookie 逐条回传核心（cookies.import），
 * 之后 UC / 百度等解析器发请求时会自动携带。
 */
public class LoginActivity extends Activity {
    private WebView web;
    private String pan = "";
    private String loginUrl = "";
    private String domain = "";
    private TextView titleView;
    private String hookJs = "";
    /** 静默刷新模式：透明 1x1 WebView 自动加载并采集，不显示界面、不弹 Toast。 */
    private boolean silent = false;
    private boolean silentDone = false;
    private long silentStartedAt = 0;
    private boolean silentPageDone = false;
    private long silentPageDoneAt = 0;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        Intent it0 = getIntent();
        boolean sil = it0 != null && it0.getBooleanExtra("silent", false);
        if (sil) setTheme(android.R.style.Theme_Translucent_NoTitleBar);
        super.onCreate(savedInstanceState);
        Intent it = getIntent();
        pan = it.getStringExtra("pan");
        loginUrl = it.getStringExtra("url");
        if (pan == null) pan = "";
        if (loginUrl == null || loginUrl.isEmpty()) loginUrl = "https://pan.baidu.com/";
        domain = domainOf(pan);
        silent = sil;
        silentStartedAt = System.currentTimeMillis();

        if (silent) {
            getWindow().setBackgroundDrawable(new android.graphics.drawable.ColorDrawable(Color.TRANSPARENT));
            android.widget.FrameLayout rootF = new android.widget.FrameLayout(this);
            web = new WebView(this);
            web.setBackgroundColor(Color.TRANSPARENT);
            rootF.addView(web, new android.widget.FrameLayout.LayoutParams(1, 1));
            setContentView(rootF);
        } else {
            LinearLayout root = new LinearLayout(this);
            root.setOrientation(LinearLayout.VERTICAL);
            root.setBackgroundColor(Color.parseColor("#0B1220"));
            root.setFitsSystemWindows(true);

            LinearLayout bar = new LinearLayout(this);
            bar.setOrientation(LinearLayout.HORIZONTAL);
            bar.setBackgroundColor(Color.parseColor("#111C2E"));
            bar.setPadding(dp(12), dp(8), dp(8), dp(8));
            bar.setGravity(android.view.Gravity.CENTER_VERTICAL);

            titleView = new TextView(this);
            titleView.setText("网页登录 · " + panLabel(pan));
            titleView.setTextColor(Color.parseColor("#E2E8F0"));
            titleView.setTextSize(TypedValue.COMPLEX_UNIT_SP, 16);
            LinearLayout.LayoutParams tl = new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f);
            bar.addView(titleView, tl);

            Button done = new Button(this);
            done.setText("完成登录");
            done.setAllCaps(false);
            done.setOnClickListener(v -> finishAndSave());
            bar.addView(done, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT));
            root.addView(bar, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

            web = new WebView(this);
            web.setBackgroundColor(Color.parseColor("#0B1220"));
            root.addView(web, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f));
            setContentView(root);
        }

        WebSettings s = web.getSettings();
        s.setJavaScriptEnabled(true);
        s.setDomStorageEnabled(true);
        s.setDatabaseEnabled(true);
        s.setMixedContentMode(WebSettings.MIXED_CONTENT_ALWAYS_ALLOW);
        s.setCacheMode(WebSettings.LOAD_DEFAULT);

        CookieManager cm = CookieManager.getInstance();
        cm.setAcceptCookie(true);
        cm.setAcceptThirdPartyCookies(web, true);

        try (java.io.InputStream is = getAssets().open("login_hook.js")) {
            byte[] buf = new byte[Math.max(1024, is.available())];
            java.io.ByteArrayOutputStream bos = new java.io.ByteArrayOutputStream();
            byte[] tmp = new byte[4096];
            int n;
            while ((n = is.read(tmp)) > 0) bos.write(tmp, 0, n);
            hookJs = new String(bos.toByteArray(), "UTF-8");
        } catch (Throwable ignored) {
            hookJs = "";
        }

        web.setWebViewClient(new WebViewClient() {
            @Override
            public void onPageStarted(WebView view, String url, android.graphics.Bitmap favicon) {
                // 尽早注入：捕获网页端自己发起的 captcha/init 与 Authorization
                if (!hookJs.isEmpty()) view.evaluateJavascript(hookJs, null);
            }

            @Override
            public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) {
                Uri u = request.getUrl();
                if (u != null && ("http".equals(u.getScheme()) || "https".equals(u.getScheme()))) return false;
                // 第三方 App 唤起（如 baidu://）交给系统
                try {
                    startActivity(new Intent(Intent.ACTION_VIEW, u));
                } catch (Throwable ignored) {
                }
                return true;
            }

            @Override
            public void onPageFinished(WebView view, String url) {
                if (!hookJs.isEmpty()) view.evaluateJavascript(hookJs, null);
                if (!silent) {
                    String t = view.getTitle();
                    if (!TextUtils.isEmpty(t) && titleView != null) titleView.setText("网页登录 · " + t);
                } else {
                    silentPageDone = true;
                    silentPageDoneAt = System.currentTimeMillis();
                }
            }
        });
        web.setWebChromeClient(new WebChromeClient());
        web.loadUrl(loginUrl);
        if (silent) {
            // 不依赖 onPageFinished（重页面/SPA 可能很晚甚至不回调）：加载 1.2s 后开始轮询
            web.postDelayed(this::silentPoll, 1200);
            web.postDelayed(this::saveSilent, 14000);
        }
    }

    /** 静默轮询：迅雷一抓到本次新生成的 captcha/init + Authorization 就立即保存；
     *  其它网盘等页面加载完成后约 1s 保存 Cookie/localStorage（最迟 9s 兜底）。 */
    private void silentPoll() {
        if (silentDone || web == null) return;
        long elapsed = System.currentTimeMillis() - silentStartedAt;
        if ("xunlei".equals(pan)) {
            web.evaluateJavascript(
                    "(function(){try{return JSON.stringify({cap:localStorage.getItem('__xd_xunlei_cap')||'',auth:localStorage.getItem('__xd_xunlei_auth')||''});}catch(e){return '{}';}})()",
                    val -> {
                        if (silentDone) return;
                        boolean fresh = false;
                        try {
                            Object d = new org.json.JSONTokener(val == null ? "null" : val).nextValue();
                            String txt = (d instanceof String) ? (String) d : (d == null ? "" : d.toString());
                            JSONObject o = new JSONObject(txt);
                            JSONObject cap = parseJsonLoose(o.optString("cap", ""));
                            JSONObject auth = parseJsonLoose(o.optString("auth", ""));
                            fresh = cap != null && auth != null
                                    && cap.optLong("t", 0) >= silentStartedAt
                                    && auth.optLong("t", 0) >= silentStartedAt;
                        } catch (Throwable ignored) {
                        }
                        if (fresh || System.currentTimeMillis() - silentStartedAt > 13000) saveSilent();
                        else if (web != null) web.postDelayed(this::silentPoll, 500);
                    });
        } else {
            long sinceDone = silentPageDoneAt > 0 ? System.currentTimeMillis() - silentPageDoneAt : -1;
            if ((silentPageDone && sinceDone > 1000) || elapsed > 9000) saveSilent();
            else web.postDelayed(this::silentPoll, 400);
        }
    }

    private void saveSilent() {
        if (silentDone) return;
        silentDone = true;
        Log.d("XDLogin", "silent capture (" + pan + ")");
        finishAndSave();
    }

    private int dp(int v) {
        return (int) (v * getResources().getDisplayMetrics().density + 0.5f);
    }

    private static String panLabel(String pan) {
        switch (pan) {
            case "quark": return "夸克网盘";
            case "uc": return "UC 网盘";
            case "baidu": return "百度网盘";
            case "123": return "123 云盘";
            case "xunlei": return "迅雷云盘";
            case "lanzou": return "蓝奏云";
            case "ilanzou": return "蓝奏优享";
            default: return pan;
        }
    }

    /** 与 Rust 核心 auth_domain 保持一致的注册域。 */
    private static String domainOf(String pan) {
        switch (pan) {
            case "uc": return "uc.cn";
            case "baidu": return "baidu.com";
            case "123": return "123pan.com";
            case "xunlei": return "xunlei.com";
            case "quark": return "quark.cn";
            case "lanzou": return "lanzou.com";
            case "ilanzou": return "ilanzou.com";
            default: return "";
        }
    }

    /** 点击「完成登录」：先读 localStorage 与钩子捕获的网页身份/请求头，再收集 Cookie 并同步写入核心。 */
    private void finishAndSave() {
        if (web == null) {
            readAndSave("{\"ls\":{}}");
            return;
        }
        web.evaluateJavascript(
                "(function(){try{var o={};for(var i=0;i<localStorage.length;i++){var k=localStorage.key(i);var v=localStorage.getItem(k);if(k&&v&&v.length<8192)o[k]=v;}return JSON.stringify({ls:o,cap:localStorage.getItem('__xd_xunlei_cap')||'',auth:localStorage.getItem('__xd_xunlei_auth')||''});}catch(e){return '{\"ls\":{}}';}})()",
                this::readAndSave);
    }

    /** evaluateJavascript 回调值是 JS 字符串字面量（如 "{\"ls\":{}}"），先还原成 JSON 文本。 */
    private void readAndSave(String jsValue) {
        Log.d("XDLogin", "rawJs len=" + (jsValue == null ? -1 : jsValue.length()));
        String payload = "{\"ls\":{}}";
        try {
            Object decoded = new org.json.JSONTokener(jsValue == null ? "null" : jsValue).nextValue();
            if (decoded instanceof String) payload = (String) decoded;
            else if (decoded != null) payload = decoded.toString();
        } catch (Throwable ignored) {
        }
        JSONObject root;
        try {
            root = new JSONObject(payload);
        } catch (Throwable e) {
            root = new JSONObject();
        }
        JSONObject ls = root.optJSONObject("ls");
        if (ls == null) ls = new JSONObject();
        StringBuilder kb = new StringBuilder();
        try {
            java.util.Iterator<String> it = ls.keys();
            while (it.hasNext()) {
                String k = it.next();
                String v = ls.optString(k, "");
                kb.append(k).append("(").append(v.length()).append(") ");
            }
        } catch (Throwable ignored) {
        }
        Log.d("XDLogin", "payloadLen=" + payload.length() + " lsKeys=" + kb + " capLen=" + root.optString("cap", "").length() + " authLen=" + root.optString("auth", "").length());
        saveLoginInfo(ls, root.optString("cap", ""), root.optString("auth", ""));
    }

    private static boolean looksLikeTokenValue(String v) {
        if (v == null) return false;
        String t = v.trim();
        if (t.length() < 16 || t.length() > 4096) return false;
        String lower = t.toLowerCase();
        if (lower.equals("undefined") || lower.equals("null") || lower.startsWith("{") || lower.startsWith("[")) return false;
        return true;
    }

    /** 从字符串里尽力解析 JSON 对象（兼容二次编码，如 "{\"a\":1}"）。 */
    private static JSONObject parseJsonLoose(String raw) {
        if (raw == null) return null;
        String t = raw.trim();
        for (int i = 0; i < 2 && t.length() >= 2 && t.startsWith("\"") && t.endsWith("\""); i++) {
            try {
                Object d = new org.json.JSONTokener(t).nextValue();
                if (d instanceof String) t = ((String) d).trim();
                else break;
            } catch (Throwable e) {
                t = t.substring(1, t.length() - 1).trim();
            }
        }
        if (!t.startsWith("{")) return null;
        try {
            return new JSONObject(t);
        } catch (Throwable e) {
            return null;
        }
    }

    /** 迅雷：从 localStorage 任意值里找 {"token_type":"Bearer","access_token":"..."}（可能二次编码）。 */
    private String findAccessTokenInLocalStorage(JSONObject ls) {
        try {
            java.util.Iterator<String> it = ls.keys();
            while (it.hasNext()) {
                String k = it.next();
                String v = ls.optString(k, "");
                JSONObject o = parseJsonLoose(v);
                if (o == null) continue;
                String at = o.optString("access_token", "");
                if (!looksLikeTokenValue(at)) {
                    JSONObject nested = parseJsonLoose(o.optString("data", ""));
                    if (nested != null) {
                        at = nested.optString("access_token", "");
                        o = nested;
                    }
                }
                if (looksLikeTokenValue(at)) {
                    String tt = o.optString("token_type", "Bearer");
                    if (tt.isEmpty()) tt = "Bearer";
                    return tt + " " + at.trim();
                }
            }
        } catch (Throwable ignored) {
        }
        return null;
    }

    /** 123：优先 tokenSet.token / authorToken，其次 Cookie 中的 *token*。 */
    private String find123Token(JSONObject ls, Map<String, String> cookies) {
        try {
            String[] keys = new String[]{"tokenSet", "authorToken", "author_token", "token"};
            for (String k : keys) {
                String v = ls.optString(k, "");
                if (v.isEmpty()) continue;
                JSONObject o = parseJsonLoose(v);
                String cand = o != null ? o.optString("token", "") : v;
                if (looksLikeTokenValue(cand)) return cand.trim();
            }
            // 其他键兜底：名字带 token/author
            java.util.Iterator<String> it = ls.keys();
            while (it.hasNext()) {
                String k = it.next();
                String kl = k.toLowerCase();
                if (!kl.contains("token") && !kl.contains("author")) continue;
                String cand = ls.optString(k, "");
                JSONObject o = parseJsonLoose(cand);
                if (o != null) cand = o.optString("token", "");
                if (looksLikeTokenValue(cand)) return cand.trim();
            }
        } catch (Throwable ignored) {
        }
        for (Map.Entry<String, String> e : cookies.entrySet()) {
            String n = e.getKey().toLowerCase();
            if (n.contains("token") || n.contains("sso")) {
                String v = e.getValue() == null ? "" : e.getValue().trim();
                if (looksLikeTokenValue(v)) return v;
            }
        }
        return null;
    }

    /** 收集当前登录域 Cookie + 网盘凭据（Authorization / 迅雷网页身份），同步回传核心。 */
    private void saveLoginInfo(JSONObject ls, String capStr, String authSniff) {
        try {
            CookieManager cm = CookieManager.getInstance();
            cm.flush();
            Map<String, String> picked = new LinkedHashMap<>();
            String[] probes = new String[]{
                    "https://" + domain + "/",
                    "https://www." + domain + "/",
                    loginUrl
            };
            if (!domain.isEmpty()) {
                for (String u : probes) {
                    String c = cm.getCookie(u);
                    if (c == null || c.isEmpty()) continue;
                    for (String part : c.split(";")) {
                        String p = part.trim();
                        int eq = p.indexOf('=');
                        if (eq <= 0) continue;
                        picked.put(p.substring(0, eq), p.substring(eq + 1));
                    }
                }
            }
            boolean isTokenPan = "123".equals(pan) || "xunlei".equals(pan);
            String authorization = null;
            JSONObject webSign = null;
            if ("xunlei".equals(pan)) {
                JSONObject sn = parseJsonLoose(authSniff);
                if (sn != null && looksLikeTokenValue(sn.optString("authorization", ""))) {
                    String a = sn.optString("authorization", "").trim();
                    authorization = a.toLowerCase().startsWith("bearer ") ? a : "Bearer " + a;
                }
                if (authorization == null) authorization = findAccessTokenInLocalStorage(ls);
                if (authorization == null) {
                    // 兜底：Cookie 中可能直接带 authorization 字段
                    for (Map.Entry<String, String> e : picked.entrySet()) {
                        if (e.getKey().equalsIgnoreCase("authorization") && looksLikeTokenValue(e.getValue())) {
                            String a = e.getValue().trim();
                            authorization = a.toLowerCase().startsWith("bearer ") ? a : "Bearer " + a;
                            break;
                        }
                    }
                }
                webSign = parseJsonLoose(capStr);
                if (webSign != null) {
                    JSONObject meta = webSign.optJSONObject("meta");
                    if (webSign.optString("client_id", "").isEmpty() || meta == null || meta.optString("captcha_sign", "").isEmpty()) {
                        webSign = null;
                    }
                }
            } else if ("123".equals(pan)) {
                authorization = find123Token(ls, picked);
            }

            boolean any = false;
            String base = "login-" + System.currentTimeMillis();

            if (!picked.isEmpty()) {
                JSONArray arr = new JSONArray();
                for (Map.Entry<String, String> e : picked.entrySet()) {
                    JSONObject o = new JSONObject();
                    o.put("domain", domain);
                    o.put("name", e.getKey());
                    o.put("value", e.getValue());
                    arr.put(o);
                }
                JSONObject params = new JSONObject();
                params.put("cookies", arr);
                any |= CoreClient.get().requestSync(base + "-c", "cookies.import", params.toString(), 3000);
            }
            if (authorization != null && !authorization.isEmpty()) {
                JSONObject ap = new JSONObject();
                ap.put("pan", pan);
                ap.put("authorization", authorization);
                if (webSign != null) ap.put("web_sign", webSign);
                any |= CoreClient.get().requestSync(base + "-a", "auth.set", ap.toString(), 3000);
            }
            if (!any) {
                if (silent) {
                    setResult(RESULT_CANCELED);
                    finish();
                    return;
                }
                Toast.makeText(this, "没有获取到登录信息：请确认页面显示已登录后再点「完成登录」", Toast.LENGTH_LONG).show();
                return;
            }
            String tip;
            if (isTokenPan && authorization == null) {
                tip = "已保存 Cookie，但未检测到登录令牌；如仍提示需要登录，请重新网页登录并稍等页面加载完再点完成";
            } else if ("xunlei".equals(pan) && webSign == null) {
                tip = "已保存迅雷令牌，但未捕获网页验证身份；如取链提示验证失败，请重新打开登录页停留几秒再点完成登录";
            } else {
                tip = "登录信息已保存（Cookie " + picked.size() + " 项" + (authorization != null ? " + 令牌" : "") + (webSign != null ? " + 网页身份" : "") + "）";
            }
            if (!silent) Toast.makeText(this, tip, Toast.LENGTH_LONG).show();
            setResult(RESULT_OK);
            finish();
        } catch (Throwable t) {
            if (silent) {
                setResult(RESULT_CANCELED);
                finish();
                return;
            }
            Toast.makeText(this, "保存登录信息失败: " + t.getMessage(), Toast.LENGTH_LONG).show();
        }
    }

    @Override
    public void onBackPressed() {
        if (web != null && web.canGoBack()) {
            web.goBack();
        } else {
            setResult(RESULT_CANCELED);
            super.onBackPressed();
        }
    }

    @Override
    protected void onDestroy() {
        if (web != null) {
            try {
                web.stopLoading();
                web.destroy();
            } catch (Throwable ignored) {
            }
            web = null;
        }
        super.onDestroy();
    }
}
