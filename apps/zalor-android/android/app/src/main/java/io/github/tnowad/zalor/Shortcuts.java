package io.github.tnowad.zalor;

import android.annotation.TargetApi;
import android.app.Person;
import android.content.Context;
import android.content.Intent;
import android.content.LocusId;
import android.content.pm.ShortcutInfo;
import android.content.pm.ShortcutManager;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.drawable.Icon;
import android.net.Uri;
import android.os.Build;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;

/**
 * The recent chats as dynamic shortcuts: in the launcher's long-press menu, as direct share
 * targets (res/xml/shortcuts.xml) and as the system's "conversations". Rust says which chats
 * (zalor_ui::home_view): none while there is an app lock, never a hidden one.
 */
final class Shortcuts {
    /** The category res/xml/shortcuts.xml takes shares for. */
    private static final String CATEGORY = "io.github.tnowad.zalor.CHAT";
    private static final int PICTURE = 192;

    private Shortcuts() {}

    /** A picture from the app's own cache, decoded small; null if it cannot be read. */
    static Bitmap picture(String path) {
        if (path.isEmpty()) {
            return null;
        }
        BitmapFactory.Options size = new BitmapFactory.Options();
        size.inJustDecodeBounds = true;
        BitmapFactory.decodeFile(path, size);
        BitmapFactory.Options options = new BitmapFactory.Options();
        options.inSampleSize = 1;
        while (Math.max(size.outWidth, size.outHeight) / options.inSampleSize > PICTURE * 2) {
            options.inSampleSize *= 2;
        }
        return BitmapFactory.decodeFile(path, options);
    }

    private static ShortcutInfo info(Context context, String conv, String name, Bitmap picture) {
        Intent intent = Notify.openChat(context, conv).setAction(Intent.ACTION_VIEW);
        Icon icon = picture != null ? Icon.createWithAdaptiveBitmap(picture)
                : Icon.createWithResource(context, R.mipmap.ic_launcher);
        String label = name.isEmpty() ? "zalor" : name;
        ShortcutInfo.Builder builder = new ShortcutInfo.Builder(context, conv)
                .setShortLabel(label)
                .setIcon(icon)
                .setIntent(intent)
                .setCategories(Collections.singleton(CATEGORY));
        if (Build.VERSION.SDK_INT >= 29) {
            builder.setLongLived(true)
                    .setLocusId(new LocusId(conv))
                    .setPerson(new Person.Builder().setName(label).setKey(conv).build());
        }
        return builder.build();
    }

    /** A chat that just wrote, for its notification. */
    @TargetApi(30)
    static void push(Context context, String conv, String name, Bitmap picture) {
        ShortcutManager manager = context.getSystemService(ShortcutManager.class);
        try {
            manager.pushDynamicShortcut(info(context, conv, name, picture));
        } catch (RuntimeException e) {
            // Rate limited: the notification goes without it.
        }
    }

    static void set(Context context, String[] convs, String[] names, String[] avatars) {
        ShortcutManager manager = context.getSystemService(ShortcutManager.class);
        List<ShortcutInfo> list = new ArrayList<>();
        int room = manager.getMaxShortcutCountPerActivity() - manager.getManifestShortcuts().size();
        for (int i = 0; i < convs.length && i < room; i++) {
            list.add(info(context, convs[i], names[i], picture(avatars[i])));
        }
        try {
            manager.setDynamicShortcuts(list);
        } catch (RuntimeException e) {
            // Rate limited in the background: the next change sets them.
        }
    }

    /** Chats that were hidden: the launcher keeps nothing of them. */
    static void forget(Context context, String[] convs) {
        if (convs.length == 0) {
            return;
        }
        ShortcutManager manager = context.getSystemService(ShortcutManager.class);
        List<String> ids = Arrays.asList(convs);
        unname(context, manager, ids);
        if (Build.VERSION.SDK_INT >= 30) {
            manager.removeLongLivedShortcuts(ids);
        }
        manager.removeDynamicShortcuts(ids);
    }

    /**
     * A shortcut the user pinned cannot be removed: it loses the chat's name and picture. With
     * null, every one.
     */
    private static void unname(Context context, ShortcutManager manager, List<String> convs) {
        List<ShortcutInfo> plain = new ArrayList<>();
        for (ShortcutInfo pinned : manager.getPinnedShortcuts()) {
            String id = pinned.getId();
            if (!pinned.isDeclaredInManifest() && (convs == null || convs.contains(id))) {
                plain.add(info(context, id, "", null));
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

    /** Signed out, or locked: no chat's name stays with the launcher. */
    static void clear(Context context) {
        ShortcutManager manager = context.getSystemService(ShortcutManager.class);
        unname(context, manager, null);
        if (Build.VERSION.SDK_INT >= 30) {
            List<String> ids = new ArrayList<>();
            for (ShortcutInfo shortcut : manager.getShortcuts(
                    ShortcutManager.FLAG_MATCH_DYNAMIC | ShortcutManager.FLAG_MATCH_CACHED
                            | ShortcutManager.FLAG_MATCH_PINNED)) {
                ids.add(shortcut.getId());
            }
            if (!ids.isEmpty()) {
                // Not disabled: the same chat's shortcut may be published again.
                manager.removeLongLivedShortcuts(ids);
            }
        }
        manager.removeAllDynamicShortcuts();
    }
}
