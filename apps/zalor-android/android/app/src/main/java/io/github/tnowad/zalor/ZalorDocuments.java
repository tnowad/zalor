package io.github.tnowad.zalor;

import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.database.Cursor;
import android.database.MatrixCursor;
import android.net.Uri;
import android.os.CancellationSignal;
import android.os.ParcelFileDescriptor;
import android.provider.DocumentsContract;
import android.provider.DocumentsContract.Document;
import android.provider.DocumentsContract.Root;
import android.provider.DocumentsProvider;

import java.io.File;
import java.io.FileNotFoundException;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;

/**
 * zalor in the system's file picker: the downloaded files by date, read only. Only the system
 * reaches it (MANAGE_DOCUMENTS), it is a disabled component until the setting is on, and it
 * lists what the index says and nothing else (shell/phone/documents.rs, which writes it, holds
 * the rules). It works without the app running and without the native library.
 */
public final class ZalorDocuments extends DocumentsProvider {
    private static final String[] ROOT_COLUMNS = {Root.COLUMN_ROOT_ID,
            Root.COLUMN_DOCUMENT_ID, Root.COLUMN_TITLE, Root.COLUMN_ICON, Root.COLUMN_FLAGS,
            Root.COLUMN_MIME_TYPES};
    private static final String[] COLUMNS = {Document.COLUMN_DOCUMENT_ID,
            Document.COLUMN_DISPLAY_NAME, Document.COLUMN_MIME_TYPE, Document.COLUMN_SIZE,
            Document.COLUMN_LAST_MODIFIED, Document.COLUMN_FLAGS};

    private static String authority(Context context) {
        return context.getPackageName() + ".documents";
    }

    /**
     * Called from Rust. Shows or removes zalor in the picker; `revoke` are documents whose
     * grants go. Turned off, every grant goes.
     */
    public static void apply(Context context, boolean on, String[] revoke) {
        String authority = authority(context);
        int access = Intent.FLAG_GRANT_READ_URI_PERMISSION
                | Intent.FLAG_GRANT_WRITE_URI_PERMISSION;
        // Each on its own: a grant that cannot be taken back never leaves the provider on.
        for (String id : revoke) {
            HomeSurfaces.cleanUp(() -> context.revokeUriPermission(
                    DocumentsContract.buildDocumentUri(authority, id), access));
        }
        if (!on) {
            // The authority alone covers every document and tree under it.
            HomeSurfaces.cleanUp(() -> context.revokeUriPermission(
                    new Uri.Builder().scheme("content").authority(authority).build(), access),
                    () -> context.revokeUriPermission(DocumentsContract.buildTreeDocumentUri(
                            authority, DocumentIndex.ROOT), access));
        }
        HomeSurfaces.cleanUp(() -> context.getPackageManager().setComponentEnabledSetting(
                new ComponentName(context, ZalorDocuments.class),
                on ? PackageManager.COMPONENT_ENABLED_STATE_ENABLED
                        : PackageManager.COMPONENT_ENABLED_STATE_DISABLED,
                PackageManager.DONT_KILL_APP),
                () -> context.getContentResolver().notifyChange(
                        DocumentsContract.buildRootsUri(authority), null));
    }

    @Override
    public boolean onCreate() {
        return true;
    }

    private File indexFile() {
        return new File(getContext().getFilesDir(), "documents/index");
    }

    /** There is an index and it is not too old to be believed. */
    private boolean listed() {
        File file = indexFile();
        return file.isFile()
                && DocumentIndex.fresh(file.lastModified(), System.currentTimeMillis());
    }

    /** Read anew for every call: what was withdrawn a moment ago is gone. */
    private DocumentIndex index() {
        if (!listed()) {
            return DocumentIndex.parse("");
        }
        try {
            return DocumentIndex.parse(new String(
                    Files.readAllBytes(indexFile().toPath()), StandardCharsets.UTF_8));
        } catch (IOException e) {
            return DocumentIndex.parse("");
        }
    }

    @Override
    public Cursor queryRoots(String[] projection) {
        MatrixCursor roots = new MatrixCursor(projection != null ? projection : ROOT_COLUMNS);
        if (listed()) {
            roots.newRow()
                    .add(Root.COLUMN_ROOT_ID, DocumentIndex.ROOT)
                    .add(Root.COLUMN_DOCUMENT_ID, DocumentIndex.ROOT)
                    .add(Root.COLUMN_TITLE, "zalor")
                    .add(Root.COLUMN_ICON, R.mipmap.ic_launcher)
                    .add(Root.COLUMN_FLAGS,
                            Root.FLAG_LOCAL_ONLY | Root.FLAG_SUPPORTS_IS_CHILD)
                    .add(Root.COLUMN_MIME_TYPES, "*/*");
        }
        return roots;
    }

    private static void folder(MatrixCursor cursor, String id, String name) {
        cursor.newRow()
                .add(Document.COLUMN_DOCUMENT_ID, id)
                .add(Document.COLUMN_DISPLAY_NAME, name)
                .add(Document.COLUMN_MIME_TYPE, Document.MIME_TYPE_DIR)
                .add(Document.COLUMN_FLAGS, 0);
    }

    private static void file(MatrixCursor cursor, DocumentIndex.Entry entry) {
        cursor.newRow()
                .add(Document.COLUMN_DOCUMENT_ID, entry.id)
                .add(Document.COLUMN_DISPLAY_NAME, entry.name)
                .add(Document.COLUMN_MIME_TYPE, entry.mime)
                .add(Document.COLUMN_SIZE, entry.size)
                .add(Document.COLUMN_LAST_MODIFIED, entry.millis)
                .add(Document.COLUMN_FLAGS, 0);
    }

    @Override
    public Cursor queryDocument(String id, String[] projection) throws FileNotFoundException {
        MatrixCursor cursor = new MatrixCursor(projection != null ? projection : COLUMNS);
        DocumentIndex index = index();
        String day = index.day(id);
        DocumentIndex.Entry entry = index.file(id);
        if (DocumentIndex.ROOT.equals(id) && listed()) {
            folder(cursor, id, "zalor");
        } else if (day != null) {
            folder(cursor, id, day);
        } else if (entry != null) {
            file(cursor, entry);
        } else {
            throw new FileNotFoundException("no such document");
        }
        return cursor;
    }

    @Override
    public Cursor queryChildDocuments(String parent, String[] projection, String order)
            throws FileNotFoundException {
        MatrixCursor cursor = new MatrixCursor(projection != null ? projection : COLUMNS);
        DocumentIndex index = index();
        String day = index.day(parent);
        if (DocumentIndex.ROOT.equals(parent)) {
            for (String each : index.days()) {
                folder(cursor, DocumentIndex.dayId(each), each);
            }
        } else if (day != null) {
            for (DocumentIndex.Entry entry : index.filesOf(day)) {
                file(cursor, entry);
            }
        } else {
            throw new FileNotFoundException("no such folder");
        }
        return cursor;
    }

    @Override
    public boolean isChildDocument(String parent, String child) {
        return index().isChild(parent, child);
    }

    @Override
    public ParcelFileDescriptor openDocument(String id, String mode, CancellationSignal signal)
            throws FileNotFoundException {
        if (!"r".equals(mode)) {
            throw new FileNotFoundException("read only");
        }
        DocumentIndex.Entry entry = index().file(id);
        File file = entry == null ? null
                : DocumentIndex.confined(getContext().getFilesDir(), entry);
        if (file == null) {
            throw new FileNotFoundException("no such document");
        }
        return ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY);
    }
}
