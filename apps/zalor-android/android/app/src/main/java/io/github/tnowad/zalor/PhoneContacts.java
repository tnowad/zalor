package io.github.tnowad.zalor;

import android.app.Activity;
import android.content.ActivityNotFoundException;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ShortcutInfo;
import android.content.pm.ShortcutManager;
import android.database.Cursor;
import android.graphics.drawable.Icon;
import android.net.Uri;
import android.os.Bundle;
import android.provider.ContactsContract;
import android.provider.ContactsContract.CommonDataKinds.Phone;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;

/**
 * The phone's own contacts screens and pinned call shortcuts (shell/phone). No permission: the
 * user picks or saves in the system's screen, and only the one contact picked comes back. As an
 * activity it is the see-through one that waits for the picker.
 */
public final class PhoneContacts extends Activity {
    /** A shortcut's id is not a chat's: the chats' own shortcuts keep theirs. */
    private static final String CALL = "call:";

    private static native void nativePicked(String name, String number);

    /** Called from Rust. */
    public static boolean add(Context context, String name, String phone) {
        Intent intent = new Intent(Intent.ACTION_INSERT, ContactsContract.Contacts.CONTENT_URI)
                .putExtra(ContactsContract.Intents.Insert.NAME, name)
                .putExtra(ContactsContract.Intents.Insert.PHONE, phone);
        return start(context, intent);
    }

    /** Called from Rust. */
    public static boolean pick(Context context) {
        if (new Intent(Intent.ACTION_PICK, Phone.CONTENT_URI)
                .resolveActivity(context.getPackageManager()) == null
                && android.os.Build.VERSION.SDK_INT < 30) {
            return false;
        }
        return start(context, new Intent(context, PhoneContacts.class));
    }

    private static boolean start(Context context, Intent intent) {
        try {
            context.startActivity(intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
            return true;
        } catch (ActivityNotFoundException e) {
            return false;
        }
    }

    /** Called from Rust. Tapping it opens zalor, which asks before it calls. */
    public static boolean pinCall(Context context, String conv, String name) {
        ShortcutManager manager = context.getSystemService(ShortcutManager.class);
        if (!manager.isRequestPinShortcutSupported()) {
            return false;
        }
        try {
            return manager.requestPinShortcut(call(context, conv, name), null);
        } catch (RuntimeException e) {
            // Not in front, or too many.
            return false;
        }
    }

    private static ShortcutInfo call(Context context, String conv, String name) {
        Intent intent = new Intent(context, ZalorActivity.class)
                .setAction(Intent.ACTION_VIEW)
                .setData(Uri.parse("zalor://call/" + conv));
        String label = name.isEmpty() ? "zalor" : name;
        return new ShortcutInfo.Builder(context, CALL + conv)
                .setShortLabel(label)
                .setIcon(Icon.createWithResource(context, R.mipmap.ic_launcher))
                .setIntent(intent)
                .build();
    }

    /**
     * Called from Rust. A pinned shortcut cannot be removed: it loses the person's name. With
     * null, every call shortcut does.
     */
    public static void unname(Context context, String[] convs) {
        ShortcutManager manager = context.getSystemService(ShortcutManager.class);
        List<String> which = convs == null ? null : Arrays.asList(convs);
        List<ShortcutInfo> plain = new ArrayList<>();
        for (ShortcutInfo pinned : manager.getPinnedShortcuts()) {
            String id = pinned.getId();
            if (id.startsWith(CALL)) {
                String conv = id.substring(CALL.length());
                if (which == null || which.contains(conv)) {
                    plain.add(call(context, conv, ""));
                }
            }
        }
        if (!plain.isEmpty()) {
            try {
                manager.updateShortcuts(plain);
            } catch (RuntimeException e) {
                // Rate limited in the background.
            }
        }
    }

    @Override
    protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        if (saved != null) {
            return;
        }
        try {
            startActivityForResult(new Intent(Intent.ACTION_PICK, Phone.CONTENT_URI), 1);
        } catch (ActivityNotFoundException e) {
            finish();
        }
    }

    @Override
    protected void onActivityResult(int request, int result, Intent data) {
        if (result == RESULT_OK && data != null && data.getData() != null) {
            // The picker grants this one row to read, for this once.
            try (Cursor row = getContentResolver().query(data.getData(),
                    new String[] {Phone.DISPLAY_NAME, Phone.NUMBER}, null, null, null)) {
                if (row != null && row.moveToFirst() && row.getString(1) != null) {
                    String name = row.getString(0);
                    nativePicked(name == null ? "" : name, row.getString(1));
                }
            } catch (SecurityException | UnsatisfiedLinkError e) {
                // Nothing comes back: the process was started anew, or the grant is gone.
            }
        }
        finish();
    }
}
