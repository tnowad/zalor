package io.github.tnowad.zalor;

import android.annotation.TargetApi;
import android.app.Activity;
import android.content.ActivityNotFoundException;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.ContentResolver;
import android.content.ContentValues;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.content.pm.ProviderInfo;
import android.content.res.AssetFileDescriptor;
import android.database.Cursor;
import android.graphics.BitmapFactory;
import android.net.ConnectivityManager;
import android.net.Uri;
import android.os.Build;
import android.os.Environment;
import android.os.Parcelable;
import android.os.PersistableBundle;
import android.os.PowerManager;
import android.os.Process;
import android.view.DragAndDropPermissions;
import android.view.DragEvent;
import android.provider.MediaStore;
import android.provider.OpenableColumns;
import android.system.ErrnoException;
import android.system.Os;
import android.util.SparseArray;
import android.webkit.MimeTypeMap;

import androidx.core.content.FileProvider;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/**
 * Files, sharing and the clipboard: the Android side of zalor-ui's platform interface
 * (apps/zalor-android/src/platform.rs calls the public methods and provides the natives).
 *
 * What other apps send is untrusted: only content: URIs of other apps' providers are read, their
 * names are cleaned in Rust, and copies are capped. Nothing here logs a URI, a name or a content.
 * Private copies live in cacheDir/shared: "in" is emptied when the process starts, "out" (the only
 * directory the FileProvider exposes) after a day.
 */
public final class FileActions {
    // Codes shared with platform.rs.
    private static final int PICK_PHOTOS = 0;
    private static final int PICK_MEDIA = 1;
    private static final int PICK_FILES = 2;
    private static final int EXPORT_CHOSEN = 0;
    private static final int EXPORT_GALLERY = 1;
    private static final int NOTICE_SAVED = 0;
    private static final int NOTICE_SAVE_FAILED = 1;
    private static final int NOTICE_REFUSED = 2;
    private static final int NOTICE_NO_APP = 3;
    private static final int NOTICE_TOO_LARGE = 4;

    private static final int MAX_FILES = 50;
    private static final long MAX_FILE_BYTES = 1024L * 1024 * 1024;
    /** All the files of one share or pick together (the message of NOTICE_TOO_LARGE). */
    private static final long MAX_TOTAL_BYTES = 2L * 1024 * 1024 * 1024;
    private static final long FREE_MARGIN_BYTES = 200L * 1024 * 1024;
    private static final int MAX_IMAGE_BYTES = 25 * 1024 * 1024;
    private static final int MAX_TEXT_CHARS = 20000;
    private static final long OUT_LIFETIME_MS = 24L * 60 * 60 * 1000;
    // Request codes: pickers from here, save dialogs from SAVE_BASE.
    private static final int PICK_BASE = 1000;
    private static final int SAVE_BASE = 20000;

    /** False when nothing waits for the request any more. */
    private static native boolean nativePicked(int request, String[] paths);

    private static native void nativeShared(String[] paths, String text, String target, String from);

    private static native void nativeDropped(String[] paths, String text);

    private static native void nativeNotice(int notice);

    static native void nativePastedImage(byte[] image);

    private static native String nativeSafeName(String name, String extension);

    private static native boolean nativeAllowUri(String uri, String ownPackage);

    private static boolean purged;

    /**
     * The picture this process last put on the clipboard: its URI there, and the file behind it.
     * Written and read on the worker thread.
     */
    private static volatile Uri copiedUri;
    private static volatile File copiedImage;

    private final Activity activity;
    private final ExecutorService worker = Executors.newSingleThreadExecutor();
    private final SparseArray<File> saving = new SparseArray<>();
    private int nextSave = SAVE_BASE;
    private int nextCopy;

    FileActions(Activity activity) {
        this.activity = activity;
        synchronized (FileActions.class) {
            if (!purged) {
                purged = true;
                // Uploads do not outlive the process.
                delete(new File(shared(), "in"));
                expireOut();
            }
        }
    }

    // ---- Picking ----

    public void pick(int request, int kind) {
        activity.runOnUiThread(() -> {
            Intent intent;
            if (kind != PICK_FILES && Build.VERSION.SDK_INT >= 33) {
                // The system photo picker.
                intent = new Intent(MediaStore.ACTION_PICK_IMAGES);
                if (kind == PICK_PHOTOS) {
                    intent.setType("image/*");
                }
                intent.putExtra(MediaStore.EXTRA_PICK_IMAGES_MAX,
                        Math.min(MAX_FILES, MediaStore.getPickImagesMaxLimit()));
            } else {
                intent = new Intent(Intent.ACTION_OPEN_DOCUMENT);
                intent.addCategory(Intent.CATEGORY_OPENABLE);
                intent.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true);
                intent.setType(kind == PICK_PHOTOS ? "image/*" : "*/*");
                if (kind == PICK_MEDIA) {
                    intent.putExtra(Intent.EXTRA_MIME_TYPES, new String[] {"image/*", "video/*"});
                }
            }
            // Picking a file is part of using zalor: a running call stays full screen.
            intent.addFlags(Intent.FLAG_ACTIVITY_NO_USER_ACTION);
            try {
                activity.startActivityForResult(intent, PICK_BASE + request % (SAVE_BASE - PICK_BASE));
            } catch (ActivityNotFoundException e) {
                nativeNotice(NOTICE_NO_APP);
                nativePicked(request, new String[0]);
            }
        });
    }

    void onResult(int requestCode, int resultCode, Intent data) {
        boolean ok = resultCode == Activity.RESULT_OK && data != null;
        if (requestCode >= SAVE_BASE) {
            File source = saving.get(requestCode);
            saving.remove(requestCode);
            Uri target = ok ? data.getData() : null;
            if (target == null) {
                return;
            }
            if (source == null) {
                // The process ended while the dialog was open.
                nativeNotice(NOTICE_SAVE_FAILED);
                return;
            }
            worker.execute(() -> nativeNotice(
                    foreign(target) && write(source, target) ? NOTICE_SAVED : NOTICE_SAVE_FAILED));
        } else if (requestCode >= PICK_BASE) {
            int request = requestCode - PICK_BASE;
            List<Uri> uris = ok ? uris(data) : new ArrayList<>();
            worker.execute(() -> {
                String[] copies = copyAll(uris);
                // Too much was picked: the request is still answered.
                String[] paths = copies == null ? new String[0] : copies;
                // A result for an earlier process: nobody will send these.
                if (!nativePicked(request, paths)) {
                    for (String path : paths) {
                        discard(path);
                    }
                }
            });
        }
    }

    // ---- Shares from other apps ----

    /**
     * Takes a SEND or SEND_MULTIPLE intent, or text selected in another app (PROCESS_TEXT);
     * anything else is ignored.
     */
    void receive(Intent intent) {
        if (intent == null
                || (intent.getFlags() & Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY) != 0) {
            return;
        }
        String action = intent.getAction();
        boolean multiple = Intent.ACTION_SEND_MULTIPLE.equals(action);
        boolean selected = Intent.ACTION_PROCESS_TEXT.equals(action);
        if (!multiple && !selected && !Intent.ACTION_SEND.equals(action)) {
            return;
        }
        List<Uri> uris = new ArrayList<>();
        String text = null;
        // Another app's extras may be anything.
        try {
            if (multiple) {
                ArrayList<Parcelable> streams = intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM);
                if (streams != null) {
                    for (Parcelable stream : streams) {
                        add(uris, stream);
                    }
                }
            } else {
                if (!selected) {
                    add(uris, intent.getParcelableExtra(Intent.EXTRA_STREAM));
                }
                CharSequence extra = intent.getCharSequenceExtra(
                        selected ? Intent.EXTRA_PROCESS_TEXT : Intent.EXTRA_TEXT);
                if (extra != null) {
                    int length = Math.min(extra.length(), MAX_TEXT_CHARS);
                    // Never half of a surrogate pair.
                    if (length > 0 && Character.isHighSurrogate(extra.charAt(length - 1))) {
                        length--;
                    }
                    text = extra.subSequence(0, length).toString();
                }
            }
        } catch (RuntimeException e) {
            nativeNotice(NOTICE_REFUSED);
            return;
        }
        String shared = text;
        // The chat picked in the share sheet (Shortcuts.java); Rust checks that it may be.
        String target;
        try {
            target = intent.getStringExtra("android.intent.extra.shortcut.ID");
        } catch (RuntimeException e) {
            target = null;
        }
        String chosen = target;
        String from = sharer(intent);
        worker.execute(() -> {
            String[] paths = copyAll(uris);
            // A share that is too large is dropped whole: its text alone would mislead.
            if (paths != null && (paths.length > 0 || shared != null)) {
                nativeShared(paths, shared, chosen, from);
            }
        });
    }

    /**
     * The app the system says this share comes from, as "Name (package)", or null. An app can put
     * a referrer of its own in the intent: then the system's word is not to be had.
     */
    private String sharer(Intent intent) {
        try {
            if (intent.hasExtra(Intent.EXTRA_REFERRER)
                    || intent.hasExtra(Intent.EXTRA_REFERRER_NAME)) {
                return null;
            }
            Uri referrer = activity.getReferrer();
            if (referrer == null || !"android-app".equals(referrer.getScheme())) {
                return null;
            }
            String name = referrer.getHost();
            if (name == null || name.equals(activity.getPackageName())) {
                return null;
            }
            PackageManager packages = activity.getPackageManager();
            try {
                CharSequence label =
                        packages.getApplicationLabel(packages.getApplicationInfo(name, 0));
                return label + " (" + name + ")";
            } catch (PackageManager.NameNotFoundException e) {
                return name;
            }
        } catch (RuntimeException e) {
            return null;
        }
    }

    /** For a hardware keyboard's paste; the soft keyboard pastes by itself. */
    public String clipboardText() {
        ClipboardManager clipboard = activity.getSystemService(ClipboardManager.class);
        ClipData clip = clipboard.getPrimaryClip();
        if (clip == null || clip.getItemCount() == 0) {
            return null;
        }
        CharSequence text = clip.getItemAt(0).getText();
        if (text == null) {
            return null;
        }
        return text.subSequence(0, Math.min(text.length(), MAX_TEXT_CHARS)).toString();
    }

    // ---- Drag and drop from other apps (split screen, freeform windows) ----

    boolean drag(DragEvent event) {
        // What was dragged out of zalor is not dropped back into it.
        if (event.getLocalState() != null) {
            return false;
        }
        if (event.getAction() != DragEvent.ACTION_DROP) {
            return true;
        }
        ClipData clip = event.getClipData();
        if (clip == null) {
            return false;
        }
        // Held until the copies are made.
        DragAndDropPermissions permissions = activity.requestDragAndDropPermissions(event);
        List<Uri> uris = new ArrayList<>();
        StringBuilder text = new StringBuilder();
        for (int i = 0; i < clip.getItemCount(); i++) {
            ClipData.Item item = clip.getItemAt(i);
            if (item.getUri() != null) {
                add(uris, item.getUri());
            } else if (item.getText() != null && text.length() < MAX_TEXT_CHARS) {
                CharSequence words = item.getText();
                text.append(words, 0, Math.min(words.length(), MAX_TEXT_CHARS - text.length()));
            }
        }
        worker.execute(() -> {
            String[] paths = copyAll(uris);
            if (permissions != null) {
                permissions.release();
            }
            if (paths != null && (paths.length > 0 || text.length() > 0)) {
                nativeDropped(paths, text.length() > 0 ? text.toString() : null);
            }
        });
        return true;
    }

    private static void add(List<Uri> uris, Parcelable stream) {
        if (stream instanceof Uri && uris.size() < MAX_FILES) {
            uris.add((Uri) stream);
        }
    }

    private static List<Uri> uris(Intent data) {
        List<Uri> uris = new ArrayList<>();
        ClipData clip = data.getClipData();
        if (clip != null) {
            for (int i = 0; i < clip.getItemCount(); i++) {
                add(uris, clip.getItemAt(i).getUri());
            }
        } else {
            add(uris, data.getData());
        }
        return uris;
    }

    // ---- Reading another app's content ----

    /** Whether {@code uri} is a content: URI of a provider that is not ours. */
    private boolean foreign(Uri uri) {
        if (!nativeAllowUri(uri.toString(), activity.getPackageName())) {
            return false;
        }
        String authority = uri.getAuthority();
        if (authority == null) {
            return false;
        }
        authority = authority.substring(authority.lastIndexOf('@') + 1);
        ProviderInfo provider = activity.getPackageManager().resolveContentProvider(authority, 0);
        return provider == null || !activity.getPackageName().equals(provider.packageName);
    }

    private AssetFileDescriptor open(Uri uri) throws IOException {
        if (!foreign(uri)) {
            throw new IOException("refused");
        }
        AssetFileDescriptor file = activity.getContentResolver().openAssetFileDescriptor(uri, "r");
        if (file == null) {
            throw new IOException("no content");
        }
        // A provider must not hand one of our own files back to us.
        try {
            if (Os.fstat(file.getFileDescriptor()).st_uid == Process.myUid()) {
                file.close();
                throw new IOException("refused");
            }
        } catch (ErrnoException e) {
            file.close();
            throw new IOException("unreadable");
        }
        return file;
    }

    /** The private copies; null when together they are too large, and then none is left. */
    private String[] copyAll(List<Uri> uris) {
        List<String> paths = new ArrayList<>();
        boolean refused = false;
        long room = MAX_TOTAL_BYTES;
        for (Uri uri : uris) {
            File copy;
            try {
                copy = copy(uri, room);
            } catch (TooLarge e) {
                for (String path : paths) {
                    discard(path);
                }
                nativeNotice(NOTICE_TOO_LARGE);
                return null;
            }
            if (copy == null) {
                refused = true;
            } else {
                room -= copy.length();
                paths.add(copy.getAbsolutePath());
            }
        }
        if (refused) {
            nativeNotice(NOTICE_REFUSED);
        }
        return paths.toArray(new String[0]);
    }

    /** The files together go past {@link #MAX_TOTAL_BYTES}. */
    private static final class TooLarge extends Exception {}

    /**
     * A private copy in a directory of its own, so that it keeps its name. Null when it cannot
     * be taken; {@code room} is what the share may still take.
     */
    private File copy(Uri uri, long room) throws TooLarge {
        File directory = null;
        try (AssetFileDescriptor source = open(uri);
                InputStream in = source.createInputStream()) {
            String name = null;
            try (Cursor cursor = activity.getContentResolver().query(
                    uri, new String[] {OpenableColumns.DISPLAY_NAME}, null, null, null)) {
                if (cursor != null && cursor.moveToFirst()) {
                    name = cursor.getString(0);
                }
            }
            String type = activity.getContentResolver().getType(uri);
            String extension = type == null
                    ? null : MimeTypeMap.getSingleton().getExtensionFromMimeType(type);
            directory = fresh("in");
            File copy = new File(directory,
                    nativeSafeName(name == null ? "" : name, extension == null ? "" : extension));
            try (OutputStream out = new java.io.FileOutputStream(copy)) {
                // The declared size is not trusted: the copy itself is capped.
                long limit = Math.min(MAX_FILE_BYTES,
                        activity.getCacheDir().getUsableSpace() - FREE_MARGIN_BYTES);
                if (!pump(in, out, Math.min(limit, room))) {
                    if (room < limit) {
                        delete(directory);
                        throw new TooLarge();
                    }
                    throw new IOException("too large");
                }
            }
            return copy;
        } catch (IOException | RuntimeException e) {
            if (directory != null) {
                delete(directory);
            }
            return null;
        }
    }

    private static boolean pump(InputStream in, OutputStream out, long limit) throws IOException {
        byte[] buffer = new byte[64 * 1024];
        long total = 0;
        int n;
        while ((n = in.read(buffer)) != -1) {
            total += n;
            if (total > limit) {
                return false;
            }
            out.write(buffer, 0, n);
        }
        return true;
    }

    /** The bytes of a picture from the keyboard or the clipboard; null when refused. */
    byte[] readImage(Uri uri) {
        try (AssetFileDescriptor source = open(uri);
                InputStream in = source.createInputStream()) {
            ByteArrayOutputStream out = new ByteArrayOutputStream();
            return pump(in, out, MAX_IMAGE_BYTES) ? out.toByteArray() : null;
        } catch (IOException | RuntimeException e) {
            return null;
        }
    }

    /** {@code done} runs after the read: it gives back a grant, which must live until then. */
    void pasteImage(Uri uri, Runnable done) {
        worker.execute(() -> {
            byte[] image = readImage(uri);
            done.run();
            deliver(image);
        });
    }

    /**
     * Pastes the clipboard's picture. Our own provider stays refused: for the picture we copied
     * ourselves, the file we wrote is read instead, and nothing is opened through the URI.
     */
    void pasteClipboardImage(Uri uri) {
        worker.execute(() -> deliver(uri.equals(copiedUri) ? readCopied() : readImage(uri)));
    }

    private byte[] readCopied() {
        try (InputStream in = new FileInputStream(copiedImage)) {
            ByteArrayOutputStream out = new ByteArrayOutputStream();
            return pump(in, out, MAX_IMAGE_BYTES) ? out.toByteArray() : null;
        } catch (IOException | RuntimeException e) {
            return null;
        }
    }

    private static void deliver(byte[] image) {
        if (image == null) {
            nativeNotice(NOTICE_REFUSED);
        } else {
            nativePastedImage(image);
        }
    }

    // ---- Out of the app ----

    public void export(String path, int to) {
        File source = new File(path);
        if (to == EXPORT_CHOSEN || Build.VERSION.SDK_INT < 29) {
            // Before Android 10 the gallery and Downloads need the storage permission.
            activity.runOnUiThread(() -> choose(source));
        } else {
            worker.execute(() -> nativeNotice(
                    insert(source, to == EXPORT_GALLERY) ? NOTICE_SAVED : NOTICE_SAVE_FAILED));
        }
    }

    private void choose(File source) {
        Intent intent = new Intent(Intent.ACTION_CREATE_DOCUMENT);
        intent.addCategory(Intent.CATEGORY_OPENABLE);
        intent.setType(mime(source));
        intent.putExtra(Intent.EXTRA_TITLE, source.getName());
        intent.addFlags(Intent.FLAG_ACTIVITY_NO_USER_ACTION);
        int code = nextSave++;
        saving.put(code, source);
        try {
            activity.startActivityForResult(intent, code);
        } catch (ActivityNotFoundException e) {
            saving.remove(code);
            nativeNotice(NOTICE_NO_APP);
        }
    }

    private boolean write(File source, Uri target) {
        try (InputStream in = new FileInputStream(source);
                OutputStream out = activity.getContentResolver().openOutputStream(target, "wt")) {
            return out != null && pump(in, out, Long.MAX_VALUE);
        } catch (IOException | RuntimeException e) {
            return false;
        }
    }

    /** Adds a copy to the gallery or Downloads through MediaStore, which needs no permission. */
    @TargetApi(29) // export() only comes here from Android 10
    private boolean insert(File source, boolean gallery) {
        String type = mime(source);
        String name = source.getName();
        if (gallery && !type.startsWith("video/")) {
            // Received pictures are not always named for what they are.
            BitmapFactory.Options options = new BitmapFactory.Options();
            options.inJustDecodeBounds = true;
            BitmapFactory.decodeFile(source.getPath(), options);
            if (options.outMimeType != null) {
                type = options.outMimeType;
            }
        }
        Uri collection;
        String folder;
        if (gallery && type.startsWith("image/")) {
            collection = MediaStore.Images.Media.EXTERNAL_CONTENT_URI;
            folder = Environment.DIRECTORY_PICTURES;
        } else if (gallery && type.startsWith("video/")) {
            collection = MediaStore.Video.Media.EXTERNAL_CONTENT_URI;
            folder = Environment.DIRECTORY_MOVIES;
        } else {
            collection = MediaStore.Downloads.EXTERNAL_CONTENT_URI;
            folder = Environment.DIRECTORY_DOWNLOADS;
        }
        ContentValues values = new ContentValues();
        values.put(MediaStore.MediaColumns.DISPLAY_NAME, name);
        values.put(MediaStore.MediaColumns.MIME_TYPE, type);
        values.put(MediaStore.MediaColumns.RELATIVE_PATH, folder + "/zalor");
        values.put(MediaStore.MediaColumns.IS_PENDING, 1);
        ContentResolver resolver = activity.getContentResolver();
        Uri item = null;
        try {
            item = resolver.insert(collection, values);
            if (item == null || !write(source, item)) {
                throw new IllegalStateException();
            }
            values.clear();
            values.put(MediaStore.MediaColumns.IS_PENDING, 0);
            resolver.update(item, values, null, null);
            return true;
        } catch (RuntimeException e) {
            if (item != null) {
                try {
                    resolver.delete(item, null, null);
                } catch (RuntimeException ignored) {
                    // It stays pending, which MediaStore removes by itself.
                }
            }
            return false;
        }
    }

    public void openFile(String path) {
        worker.execute(() -> {
            Uri uri = expose(new File(path));
            if (uri == null) {
                nativeNotice(NOTICE_NO_APP);
                return;
            }
            Intent intent = new Intent(Intent.ACTION_VIEW);
            intent.setDataAndType(uri, mime(new File(path)));
            intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
            start(Intent.createChooser(intent, null));
        });
    }

    public void shareFile(String path) {
        worker.execute(() -> {
            Uri uri = expose(new File(path));
            if (uri == null) {
                nativeNotice(NOTICE_NO_APP);
                return;
            }
            Intent intent = new Intent(Intent.ACTION_SEND);
            intent.setType(mime(new File(path)));
            intent.putExtra(Intent.EXTRA_STREAM, uri);
            intent.setClipData(ClipData.newRawUri(null, uri));
            intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
            start(Intent.createChooser(intent, null));
        });
    }

    /** Whether data or power is to be spared: videos then do not play by themselves. */
    public boolean savesResources() {
        PowerManager power = (PowerManager) activity.getSystemService(Context.POWER_SERVICE);
        ConnectivityManager network =
                (ConnectivityManager) activity.getSystemService(Context.CONNECTIVITY_SERVICE);
        return (power != null && power.isPowerSaveMode())
                || (network != null && network.isActiveNetworkMetered());
    }

    /** For the battery page: 1 power saver, 2 data saver, 4 metered, 8 no battery optimisation. */
    public int powerState() {
        PowerManager power = (PowerManager) activity.getSystemService(Context.POWER_SERVICE);
        ConnectivityManager network =
                (ConnectivityManager) activity.getSystemService(Context.CONNECTIVITY_SERVICE);
        int bits = 0;
        if (power != null) {
            bits |= power.isPowerSaveMode() ? 1 : 0;
            bits |= power.isIgnoringBatteryOptimizations(activity.getPackageName()) ? 8 : 0;
        }
        if (network != null) {
            bits |= network.getRestrictBackgroundStatus()
                    == ConnectivityManager.RESTRICT_BACKGROUND_STATUS_ENABLED ? 2 : 0;
            bits |= network.isActiveNetworkMetered() ? 4 : 0;
        }
        return bits;
    }

    /** Rust has checked the scheme (web, mail, phone, a place on the map). */
    public void openUrl(String url) {
        Intent intent = new Intent(Intent.ACTION_VIEW, Uri.parse(url).normalizeScheme());
        // Not every map app says it takes places from web pages.
        if (!"geo".equals(intent.getScheme())) {
            intent.addCategory(Intent.CATEGORY_BROWSABLE);
        }
        start(intent);
    }

    private void start(Intent intent) {
        activity.runOnUiThread(() -> {
            try {
                activity.startActivity(intent);
            } catch (ActivityNotFoundException | SecurityException e) {
                nativeNotice(NOTICE_NO_APP);
            }
        });
    }

    // ---- Out to other apps (Outward.java) ----

    /** Called from the Rust thread. */
    public void dragFile(String path) {
        worker.execute(() -> drag(expose(new File(path))));
    }

    /** Called from the Rust thread. */
    public void dragText(String text) {
        activity.runOnUiThread(() -> Outward.drag((ZalorActivity) activity, null, text));
    }

    private void drag(Uri uri) {
        if (uri != null) {
            activity.runOnUiThread(() -> Outward.drag((ZalorActivity) activity, uri, null));
        }
    }

    /** Called from the Rust thread. */
    public int textActions() {
        return Outward.textActions((ZalorActivity) activity);
    }

    /** Called from the Rust thread. */
    public void textAction(int action, String text) {
        activity.runOnUiThread(
                () -> Outward.textAction((ZalorActivity) activity, action, text));
    }

    /** A copy of {@code source} under shared/out, as a URI another app can be granted. */
    private Uri expose(File source) {
        expireOut();
        File directory = null;
        try (InputStream in = new FileInputStream(source)) {
            directory = fresh("out");
            File copy = new File(directory, source.getName());
            try (OutputStream out = new java.io.FileOutputStream(copy)) {
                pump(in, out, Long.MAX_VALUE);
            }
            return FileProvider.getUriForFile(activity, activity.getPackageName() + ".files", copy);
        } catch (IOException | RuntimeException e) {
            if (directory != null) {
                delete(directory);
            }
            return null;
        }
    }

    // ---- Clipboard ----

    public void copyText(String text) {
        activity.runOnUiThread(() -> setClip(ClipData.newPlainText("zalor", text)));
    }

    public void copyImage(byte[] png) {
        worker.execute(() -> {
            try {
                File image = new File(fresh("out"), "image.png");
                try (OutputStream out = new java.io.FileOutputStream(image)) {
                    out.write(png);
                }
                Uri uri = FileProvider.getUriForFile(
                        activity, activity.getPackageName() + ".files", image);
                copiedUri = uri;
                copiedImage = image;
                activity.runOnUiThread(() -> setClip(
                        ClipData.newUri(activity.getContentResolver(), "zalor", uri)));
            } catch (IOException | RuntimeException e) {
                nativeNotice(NOTICE_SAVE_FAILED);
            }
        });
    }

    /** Hides the preview of what was copied: it is from a private chat. */
    static ClipData sensitive(ClipData clip) {
        PersistableBundle extras = new PersistableBundle();
        // ClipDescription.EXTRA_IS_SENSITIVE, which is new in Android 13.
        extras.putBoolean("android.content.extra.IS_SENSITIVE", true);
        clip.getDescription().setExtras(extras);
        return clip;
    }

    private void setClip(ClipData clip) {
        sensitive(clip);
        try {
            activity.getSystemService(ClipboardManager.class).setPrimaryClip(clip);
        } catch (RuntimeException e) {
            nativeNotice(NOTICE_SAVE_FAILED);
        }
    }

    // ---- Private copies ----

    /** Deletes a copy made from another app's content; other paths are left alone. */
    public void discard(String path) {
        try {
            File directory = new File(path).getCanonicalFile().getParentFile();
            if (directory != null && new File(shared(), "in").getCanonicalFile()
                    .equals(directory.getParentFile())) {
                delete(directory);
            }
        } catch (IOException e) {
            // Removed at the next start.
        }
    }

    private File shared() {
        return new File(activity.getCacheDir(), "shared");
    }

    private synchronized File fresh(String side) throws IOException {
        File parent = new File(shared(), side);
        File directory;
        do {
            directory = new File(parent, System.currentTimeMillis() + "-" + nextCopy++);
        } while (directory.exists());
        if (!directory.mkdirs()) {
            throw new IOException("no space");
        }
        return directory;
    }

    /** Called from the Rust thread, at sign-out. */
    public void forgetOut() {
        worker.execute(() -> delete(new File(shared(), "out")));
    }

    private void expireOut() {
        File[] copies = new File(shared(), "out").listFiles();
        if (copies == null) {
            return;
        }
        long oldest = System.currentTimeMillis() - OUT_LIFETIME_MS;
        for (File copy : copies) {
            if (copy.lastModified() < oldest) {
                delete(copy);
            }
        }
    }

    private static void delete(File file) {
        File[] children = file.listFiles();
        if (children != null) {
            for (File child : children) {
                delete(child);
            }
        }
        file.delete();
    }

    private static String mime(File file) {
        String name = file.getName();
        String type = MimeTypeMap.getSingleton().getMimeTypeFromExtension(
                name.substring(name.lastIndexOf('.') + 1).toLowerCase(java.util.Locale.ROOT));
        return type == null ? "application/octet-stream" : type;
    }
}
