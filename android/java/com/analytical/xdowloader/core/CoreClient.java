package com.analytical.xdowloader.core;

import android.content.Context;
import android.os.Handler;
import android.os.Looper;
import android.util.Log;

import java.io.BufferedReader;
import java.io.BufferedWriter;
import java.io.File;
import java.io.InputStreamReader;
import java.io.OutputStreamWriter;
import java.nio.charset.StandardCharsets;
import java.util.concurrent.ConcurrentHashMap;

/**
 * Rust 核心进程（libxd-core.so serve --home ... --dl-dir ...）的管理与 JSONL 管道客户端。
 *
 * 采用「独立进程 + 标准输入输出」而不是 JNI：
 * 1) Rust panic=abort 不会带崩 WebView 界面，核心崩溃可由 Java 侧自动拉起；
 * 2) 不监听任何本地端口；
 * 3) 同一份 Rust 二进制既是 APK 里的 libxd-core.so，也是 Linux/Windows 下的 xd 命令行，
 *    桌面与 Android 共用全部解析/下载逻辑。
 *
 * 协议（每行一个 JSON 对象，UTF-8）：
 *   请求  {"id":"1","method":"download.add","params":{...}}
 *   应答  {"id":"1","ok":true,"result":{...}} 或 {"id":"1","ok":false,"error":{"code":"...","message":"..."}}
 *   事件  {"event":"task.update","data":{...}}
 */
public final class CoreClient {
    private static final String TAG = "XdCore";
    private static final String LIB_NAME = "libxd-core.so";

    public interface Listener {
        /** 主线程回调：核心输出的一条 JSON 行（应答或事件）。 */
        void onLine(String line);
        /** 主线程回调：核心进程退出。 */
        void onExit(int code);
    }

    private static volatile CoreClient instance;

    public static CoreClient get() {
        CoreClient c = instance;
        if (c == null) {
            synchronized (CoreClient.class) {
                if (instance == null) instance = new CoreClient();
                c = instance;
            }
        }
        return c;
    }

    private Context app;
    private Listener listener;
    private String downloadDir = "";
    private final Handler main = new Handler(Looper.getMainLooper());
    private final Object writeLock = new Object();
    /** 同步请求等待表：id → 应答行（空串表示已登记未返回） */
    private final ConcurrentHashMap<String, String> syncWaiters = new ConcurrentHashMap<>();

    private Process proc;
    private BufferedWriter stdin;
    private boolean closing;
    private long lastAutoRestartMs;

    private CoreClient() {
    }

    public void attach(Context context, Listener l) {
        app = context.getApplicationContext();
        listener = l;
    }

    public void setDownloadDir(String dir) {
        if (dir != null && !dir.isEmpty()) downloadDir = dir;
    }

    public boolean isRunning() {
        Process p = proc;
        return p != null && p.isAlive();
    }

    /** 核心二进制：nativeLibraryDir 是 Android 10+ 少数允许 exec 的只读位置。 */
    public static File binary(Context ctx) {
        File dir = new File(ctx.getApplicationInfo().nativeLibraryDir);
        return new File(dir, LIB_NAME);
    }

    /** 应用私有数据目录（设置 / 凭据 / 任务记录）。 */
    public static String dataDir(Context ctx) {
        File d = new File(ctx.getFilesDir(), "core");
        if (!d.exists()) d.mkdirs();
        return d.getAbsolutePath();
    }

    /** 发送一条请求；首次写入失败时自动重启核心并重试一次。 */
    public boolean request(String id, String method, String paramsJson) {
        if (sendOnce(id, method, paramsJson)) return true;
        Log.w(TAG, "core request failed, restarting core: " + method);
        restartProcess();
        return sendOnce(id, method, paramsJson);
    }

    /**
     * 同步请求：写入并在 timeoutMs 内等待同 id 应答（不回调 Listener）。
     * 用于登录页把 Cookie / 令牌落盘后再关闭，避免 UI 刷新时核心尚未处理完导入。
     */
    public boolean requestSync(String id, String method, String paramsJson, long timeoutMs) {
        syncWaiters.put(id, "");
        boolean sent = sendOnce(id, method, paramsJson);
        if (!sent) {
            restartProcess();
            sent = sendOnce(id, method, paramsJson);
        }
        String line = null;
        if (sent) {
            long end = android.os.SystemClock.uptimeMillis() + timeoutMs;
            while (android.os.SystemClock.uptimeMillis() < end) {
                String cur = syncWaiters.get(id);
                if (cur != null && !cur.isEmpty()) {
                    line = cur;
                    break;
                }
                try {
                    Thread.sleep(25);
                } catch (InterruptedException e) {
                    break;
                }
            }
        }
        syncWaiters.remove(id);
        return line != null && line.contains("\"ok\":true");
    }

    private static String extractResponseId(String line) {
        // 仅快速匹配 {"id":"<id>",... 形式的应答
        if (line == null || !line.startsWith("{\"id\":\"")) return null;
        int i = 7;
        while (i < line.length()) {
            char c = line.charAt(i);
            if (c == '"' && line.charAt(i - 1) != '\\') return line.substring(7, i);
            i++;
        }
        return null;
    }

    private boolean sendOnce(String id, String method, String paramsJson) {
        ensureProcess();
        Process p = proc;
        BufferedWriter w = stdin;
        if (p == null || w == null || !p.isAlive()) return false;
        String params = (paramsJson == null || paramsJson.trim().isEmpty()) ? "{}" : paramsJson.trim();
        String line = "{\"id\":" + org.json.JSONObject.quote(id == null ? "" : id)
                + ",\"method\":" + org.json.JSONObject.quote(method)
                + ",\"params\":" + params + "}";
        synchronized (writeLock) {
            try {
                w.write(line);
                w.write('\n');
                w.flush();
                return true;
            } catch (Throwable t) {
                Log.w(TAG, "core write failed", t);
                return false;
            }
        }
    }

    public synchronized void restartProcess() {
        Process p = proc;
        if (p != null) {
            try {
                p.destroy();
            } catch (Throwable ignored) {
            }
        }
        proc = null;
        stdin = null;
        ensureProcess();
    }

    /** 核心崩溃后自动拉起（3 秒内只尝试一次，避免启动即崩形成风暴）。 */
    public synchronized void ensureStarted() {
        if (closing || app == null) return;
        if (isRunning()) return;
        long now = android.os.SystemClock.elapsedRealtime();
        if (lastAutoRestartMs > 0 && now - lastAutoRestartMs < 3000) return;
        lastAutoRestartMs = now;
        ensureProcess();
    }

    /** 主动关闭核心。 */
    public void shutdown() {
        closing = true;
        Process p = proc;
        if (p != null) {
            try {
                p.getOutputStream().close();
            } catch (Throwable ignored) {
            }
            p.destroy();
        }
        proc = null;
        stdin = null;
    }

    private synchronized void ensureProcess() {
        if (proc != null && proc.isAlive() && stdin != null) return;
        if (app == null) return;
        File bin = binary(app);
        if (!bin.isFile() || !bin.canExecute()) {
            Log.e(TAG, "core binary missing or not executable: " + bin);
            final Listener l = listener;
            if (l != null) {
                main.post(() -> l.onLine("{\"event\":\"core.error\",\"data\":{\"message\":\"核心二进制缺失或不可执行\"}}"));
            }
            return;
        }
        try {
            ProcessBuilder pb = new ProcessBuilder(
                    bin.getAbsolutePath(), "serve",
                    "--home", dataDir(app),
                    "--dl-dir", downloadDir);
            pb.environment().put("XD_HOME", dataDir(app));
            File err = new File(app.getCacheDir(), "core.err.log");
            pb.redirectErrorStream(false);
            pb.redirectError(ProcessBuilder.Redirect.appendTo(err));
            closing = false;
            proc = pb.start();
            stdin = new BufferedWriter(new OutputStreamWriter(proc.getOutputStream(), StandardCharsets.UTF_8));
            final Process p = proc;
            Thread t = new Thread(() -> readLoop(p), "xd-core-reader");
            t.setDaemon(true);
            t.start();
        } catch (Throwable t) {
            Log.e(TAG, "core start failed", t);
            proc = null;
            stdin = null;
        }
    }

    private void readLoop(Process p) {
        int code = -1;
        try (BufferedReader r = new BufferedReader(new InputStreamReader(p.getInputStream(), StandardCharsets.UTF_8), 64 * 1024)) {
            String line;
            while ((line = r.readLine()) != null) {
                // 同步请求的应答只交给等待方，不再推给前端
                String rid = extractResponseId(line);
                if (rid != null && syncWaiters.containsKey(rid)) {
                    syncWaiters.put(rid, line);
                    continue;
                }
                final String l = line;
                final Listener lis = listener;
                if (lis != null) main.post(() -> lis.onLine(l));
            }
        } catch (Throwable ignored) {
        }
        try {
            code = p.waitFor();
        } catch (Throwable ignored) {
        }
        if (proc == p) {
            proc = null;
            stdin = null;
        }
        if (!closing) {
            final int c = code;
            final Listener lis = listener;
            if (lis != null) main.post(() -> lis.onExit(c));
        }
    }
}
