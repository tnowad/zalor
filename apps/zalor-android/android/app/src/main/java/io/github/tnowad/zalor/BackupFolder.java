package io.github.tnowad.zalor;

import android.app.Activity;
import android.content.ActivityNotFoundException;
import android.content.ContentResolver;
import android.content.Context;
import android.content.Intent;
import android.database.Cursor;
import android.net.ConnectivityManager;
import android.net.NetworkCapabilities;
import android.net.Uri;
import android.os.BatteryManager;
import android.provider.DocumentsContract;
import android.provider.DocumentsContract.Document;

import java.io.ByteArrayOutputStream;
import java.io.FileNotFoundException;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.LinkedHashMap;
import java.util.Map;

/**
 * The folder of the automatic backups, chosen with the system's picker, and the conditions they
 * wait for (apps/zalor-android/src/backups.rs). Only the folder the user picked is touched; no
 * storage permission is used. The files are already encrypted when they get here.
 */
public final class BackupFolder {
    private static final int REQUEST_TREE = 41_000;
    private static final int MAX_BYTES = 600 * 1024 * 1024;

    private static native void nativeFolder(String tree, String name);

    /** For the folder picker; {@code null} once destroyed. The rest needs the context only. */
    private volatile Activity activity;
    private final Context context;

    /** With no window: the folder chosen earlier is written, and none can be chosen. */
    BackupFolder(Context context) {
        this.context = context.getApplicationContext();
    }

    BackupFolder(Activity activity) {
        this.activity = activity;
        this.context = activity.getApplicationContext();
    }

    /** The activity is destroyed; the folder goes on being written. */
    void detach() {
        activity = null;
    }

    public void choose() {
        Activity activity = this.activity;
        if (activity == null) {
            return;
        }
        activity.runOnUiThread(() -> {
            try {
                // Picking a folder is part of using zalor: a running call stays full screen.
                activity.startActivityForResult(
                        new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE)
                                .addFlags(Intent.FLAG_ACTIVITY_NO_USER_ACTION),
                        REQUEST_TREE);
            } catch (ActivityNotFoundException e) {
                // No folder picker on this phone: the card keeps saying "No folder chosen".
            }
        });
    }

    /** Whether the result was this class's. */
    boolean onResult(int requestCode, int resultCode, Intent data) {
        if (requestCode != REQUEST_TREE) {
            return false;
        }
        Uri tree = data == null ? null : data.getData();
        if (resultCode != Activity.RESULT_OK || tree == null) {
            return true;
        }
        int flags = Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_WRITE_URI_PERMISSION;
        try {
            context.getContentResolver().takePersistableUriPermission(tree, flags);
        } catch (SecurityException e) {
            return true;
        }
        nativeFolder(tree.toString(), name(tree));
        return true;
    }

    private String name(Uri tree) {
        Uri folder = DocumentsContract.buildDocumentUriUsingTree(
                tree, DocumentsContract.getTreeDocumentId(tree));
        try (Cursor c = context.getContentResolver().query(
                folder, new String[] {Document.COLUMN_DISPLAY_NAME}, null, null, null)) {
            if (c != null && c.moveToFirst() && c.getString(0) != null) {
                return c.getString(0);
            }
        } catch (RuntimeException e) {
            // The provider's own trouble: the address's last part stands in.
        }
        String last = tree.getLastPathSegment();
        return last == null ? "" : last;
    }

    /** The files of the folder, by name. */
    private Map<String, Uri> files(Uri tree) throws IOException {
        Uri children = DocumentsContract.buildChildDocumentsUriUsingTree(
                tree, DocumentsContract.getTreeDocumentId(tree));
        String[] columns = {Document.COLUMN_DISPLAY_NAME, Document.COLUMN_DOCUMENT_ID};
        Map<String, Uri> files = new LinkedHashMap<>();
        try (Cursor c = context.getContentResolver().query(children, columns, null, null, null)) {
            if (c == null) {
                throw new FileNotFoundException("no folder");
            }
            while (c.moveToNext()) {
                String name = c.getString(0);
                if (name != null) {
                    files.put(name, DocumentsContract.buildDocumentUriUsingTree(tree, c.getString(1)));
                }
            }
        }
        return files;
    }

    public String[] list(String tree) throws IOException {
        return files(Uri.parse(tree)).keySet().toArray(new String[0]);
    }

    private Uri file(String tree, String name) throws IOException {
        Uri file = files(Uri.parse(tree)).get(name);
        if (file == null) {
            throw new FileNotFoundException("no file");
        }
        return file;
    }

    public byte[] read(String tree, String name) throws IOException {
        try (InputStream in = context.getContentResolver().openInputStream(file(tree, name))) {
            if (in == null) {
                throw new FileNotFoundException("no stream");
            }
            ByteArrayOutputStream bytes = new ByteArrayOutputStream();
            byte[] buffer = new byte[64 * 1024];
            for (int n = in.read(buffer); n >= 0; n = in.read(buffer)) {
                if (bytes.size() + n > MAX_BYTES) {
                    throw new IOException("too large");
                }
                bytes.write(buffer, 0, n);
            }
            return bytes.toByteArray();
        }
    }

    /** False where there is no room for the file. */
    public boolean write(String tree, String name, byte[] bytes) throws IOException {
        Uri folder = Uri.parse(tree);
        ContentResolver resolver = context.getContentResolver();
        Uri parent = DocumentsContract.buildDocumentUriUsingTree(
                folder, DocumentsContract.getTreeDocumentId(folder));
        Uri file = DocumentsContract.createDocument(
                resolver, parent, "application/octet-stream", name);
        if (file == null) {
            throw new IOException("not created");
        }
        try (OutputStream out = resolver.openOutputStream(file, "wt")) {
            if (out == null) {
                throw new IOException("no stream");
            }
            out.write(bytes);
        } catch (IOException e) {
            String why = String.valueOf(e.getMessage());
            if (why.contains("ENOSPC") || why.contains("EDQUOT")) {
                return false;
            }
            throw e;
        }
        return true;
    }

    /** Throws where the provider cannot rename: Rust then marks the file as finished. */
    public void rename(String tree, String from, String to) throws IOException {
        if (DocumentsContract.renameDocument(
                context.getContentResolver(), file(tree, from), to) == null) {
            throw new IOException("not renamed");
        }
    }

    public void remove(String tree, String name) throws IOException {
        DocumentsContract.deleteDocument(context.getContentResolver(), file(tree, name));
    }

    /** On Wi-Fi that does not count its bytes. */
    public boolean unmeteredWifi() {
        ConnectivityManager manager = context.getSystemService(ConnectivityManager.class);
        NetworkCapabilities network = manager.getNetworkCapabilities(manager.getActiveNetwork());
        return network != null
                && network.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)
                && network.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED);
    }

    public boolean charging() {
        return context.getSystemService(BatteryManager.class).isCharging();
    }
}
