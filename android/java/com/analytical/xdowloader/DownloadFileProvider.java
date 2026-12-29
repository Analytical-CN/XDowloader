package com.analytical.xdowloader;

import android.content.ContentProvider;
import android.content.ContentValues;
import android.content.Context;
import android.database.Cursor;
import android.net.Uri;
import android.os.Environment;
import android.os.ParcelFileDescriptor;
import android.webkit.MimeTypeMap;

import java.io.File;
import java.io.FileNotFoundException;

/**
 * 只读文件提供者：把已下载文件的绝对路径包装成 content:// URI，
 * 供系统其它应用（相册 / PDF 阅读器 / 解压工具 / 视频播放器等）通过 ACTION_VIEW 直接打开。
 *
 * 背景：Android 7+ 禁止跨应用使用 file:// URI，必须用 content:// + 临时读授权。
 * 本类不做任何文件解析或格式处理，只负责按路径打开文件并给出 MIME 类型；
 * URI 权限仅随打开 Intent 临时授予接收方（provider exported=false）。
 */
public class DownloadFileProvider extends ContentProvider {
    public static final String AUTHORITY = "com.analytical.xdowloader.files";
    private static final String PATH_READ = "read";

    /** 为已下载文件生成 content:// URI。 */
    public static Uri uriFor(File file) {
        return new Uri.Builder()
                .scheme("content")
                .authority(AUTHORITY)
                .appendPath(PATH_READ)
                .appendQueryParameter("path", file.getAbsolutePath())
                .build();
    }

    /** 只允许读取本应用可合法访问的存储范围（公共存储 / 应用目录），避免沦为任意文件读取器。 */
    private boolean allowed(File f, Context ctx) {
        if (ctx == null) return false;
        try {
            String p = f.getCanonicalPath();
            File[] roots = new File[]{
                    Environment.getExternalStorageDirectory(),
                    ctx.getExternalFilesDir(null),
                    ctx.getFilesDir(),
                    ctx.getCacheDir()
            };
            for (File r : roots) {
                if (r == null) continue;
                String rp = r.getCanonicalPath();
                if (p.equals(rp) || p.startsWith(rp + File.separator)) return true;
            }
        } catch (Throwable ignored) {
        }
        return false;
    }

    private File fileOf(Uri uri) {
        if (uri == null) return null;
        java.util.List<String> segs = uri.getPathSegments();
        if (segs == null || segs.isEmpty() || !PATH_READ.equals(segs.get(0))) return null;
        String p = uri.getQueryParameter("path");
        if (p == null || p.isEmpty()) return null;
        File f = new File(p);
        return allowed(f, getContext()) ? f : null;
    }

    @Override
    public boolean onCreate() {
        return true;
    }

    @Override
    public ParcelFileDescriptor openFile(Uri uri, String mode) throws FileNotFoundException {
        File f = fileOf(uri);
        if (f == null) throw new FileNotFoundException("不允许访问的路径");
        if (!f.isFile()) throw new FileNotFoundException("文件不存在: " + f.getAbsolutePath());
        // 只读打开：忽略调用方传入的写模式
        return ParcelFileDescriptor.open(f, ParcelFileDescriptor.MODE_READ_ONLY);
    }

    @Override
    public String getType(Uri uri) {
        File f = fileOf(uri);
        if (f == null) return null;
        String name = f.getName();
        int dot = name.lastIndexOf('.');
        if (dot >= 0 && dot + 1 < name.length()) {
            String ext = name.substring(dot + 1).toLowerCase();
            String mime = MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext);
            if (mime != null && !mime.isEmpty()) return mime;
        }
        return "application/octet-stream";
    }

    @Override
    public Cursor query(Uri uri, String[] projection, String selection, String[] selectionArgs, String sortOrder) {
        return null;
    }

    @Override
    public Uri insert(Uri uri, ContentValues values) {
        return null;
    }

    @Override
    public int delete(Uri uri, String selection, String[] selectionArgs) {
        return 0;
    }

    @Override
    public int update(Uri uri, ContentValues values, String selection, String[] selectionArgs) {
        return 0;
    }
}
