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
import android.os.Build;
import android.os.PersistableBundle;

import org.json.JSONArray;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.HashSet;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Set;

/**
 * The recent chats as dynamic shortcuts: in the launcher's long-press menu, as direct share
 * targets (res/xml/shortcuts.xml) and as the system's "conversations". And the chats the user
 * pins. Rust says which chats (zalor_ui::home_view): none while there is an app lock, never a
 * hidden one.
 */
final class Shortcuts {
    /** The category res/xml/shortcuts.xml takes shares for. */
    private static final String CATEGORY = "io.github.tnowad.zalor.CHAT";
    private static final int PICTURE = 192;
    /**
     * What a chat's shortcut says it is used for, which ranks it among the share targets: bound as
     * androidx's ShortcutInfoCompat does it, a category of the capability's name and, for a
     * group, its parameter in the extras.
     */
    private static final String SEND = "actions.intent.SEND_MESSAGE";
    private static final String RECEIVE = "actions.intent.RECEIVE_MESSAGE";
    /** The call shortcuts, which are PhoneContacts': it takes their names off itself. */
    private static final String CALLS = "call:";
    /** In the extras of a shortcut that names nobody. */
    private static final String PLAIN = "plain";

    private Shortcuts() {}

    /**
     * A picture from the app's own cache, decoded small, or the initials or group composite
     * Rust asks for (Faces); null if it cannot be read.
     */
    static Bitmap picture(String path) {
        if (path.isEmpty()) {
            return null;
        }
        if (path.indexOf('\t') >= 0) {
            return Faces.draw(path);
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

    /** name: empty once the chat may no longer be named. */
    private static ShortcutInfo.Builder info(Context context, String conv, String name,
            Bitmap picture) {
        Intent intent = Notify.openChat(context, conv).setAction(Intent.ACTION_VIEW);
        String label = name.isEmpty() ? "zalor" : name;
        Icon icon = picture != null ? Icon.createWithAdaptiveBitmap(picture)
                : Icon.createWithResource(context, R.mipmap.ic_launcher);
        ShortcutInfo.Builder builder = new ShortcutInfo.Builder(context, conv)
                .setShortLabel(label)
                .setLongLabel(label)
                .setIcon(icon)
                .setIntent(intent);
        bind(builder, SEND, false);
        if (Build.VERSION.SDK_INT >= 29) {
            Person.Builder person = new Person.Builder().setName(label).setKey(conv);
            if (picture != null) {
                person.setIcon(Icon.createWithAdaptiveBitmap(picture));
            }
            builder.setLongLived(true)
                    .setPerson(person.build())
                    .setLocusId(new LocusId(conv));
        }
        return builder;
    }

    private static void bind(ShortcutInfo.Builder builder, String capability, boolean group) {
        Set<String> categories = new HashSet<>();
        categories.add(CATEGORY);
        categories.add(capability);
        builder.setCategories(categories);
        PersistableBundle extras = new PersistableBundle();
        if (group) {
            String parameter = SEND.equals(capability)
                    ? "message.recipient.@type" : "message.sender.@type";
            extras.putStringArray(capability, new String[] {parameter});
            extras.putStringArray(capability + "/" + parameter, new String[] {"Audience"});
        }
        builder.setExtras(extras);
    }

    private static boolean isGroup(JSONObject data, String conv) {
        for (String list : new String[] {"chats", "recent", "placed"}) {
            JSONObject chat = HomeSurfaces.chat(data, list, conv);
            if (chat != null) {
                return chat.optBoolean("group");
            }
        }
        return false;
    }

    /** A chat that just wrote, for its notification. */
    @TargetApi(30)
    static void push(Context context, String conv, String name, Bitmap picture) {
        ShortcutManager manager = context.getSystemService(ShortcutManager.class);
        try {
            JSONObject data = HomeSurfaces.data(context);
            ShortcutInfo.Builder shortcut = info(context, conv, name, picture);
            // It is pushed for a message that arrived.
            bind(shortcut, RECEIVE, isGroup(data, conv));
            manager.pushDynamicShortcut(shortcut.build());
        } catch (RuntimeException e) {
            // Rate limited: the notification goes without it.
        }
    }

    /** The recent chats. False if the launcher did not take them now. */
    static boolean set(Context context, JSONObject data) {
        ShortcutManager manager = context.getSystemService(ShortcutManager.class);
        JSONArray recent = data.optJSONArray("recent");
        List<ShortcutInfo> list = new ArrayList<>();
        int room = manager.getMaxShortcutCountPerActivity() - manager.getManifestShortcuts().size();
        for (int i = 0; recent != null && i < recent.length() && i < room; i++) {
            JSONObject chat = recent.optJSONObject(i);
            ShortcutInfo.Builder shortcut = info(context, chat.optString("conv"),
                    chat.optString("name"), picture(chat.optString("avatar")));
            bind(shortcut, SEND, chat.optBoolean("group"));
            list.add(shortcut.setRank(i).build());
        }
        try {
            return manager.setDynamicShortcuts(list);
        } catch (RuntimeException e) {
            // Rate limited in the background: the next change sets them.
            return false;
        }
    }

    /** Asks the launcher to put the chat on the home screen. */
    static boolean pin(Context context, JSONObject chat) {
        ShortcutManager manager = context.getSystemService(ShortcutManager.class);
        ShortcutInfo.Builder shortcut = info(context, chat.optString("conv"),
                chat.optString("name"), picture(chat.optString("avatar")));
        bind(shortcut, SEND, chat.optBoolean("group"));
        try {
            return manager.isRequestPinShortcutSupported()
                    && manager.requestPinShortcut(shortcut.build(), null);
        } catch (RuntimeException e) {
            return false;
        }
    }

    /** The ids of the chats the user pinned; a call shortcut is not one. */
    private static List<String> pinnedIds(ShortcutManager manager) {
        List<String> ids = new ArrayList<>();
        for (ShortcutInfo pinned : manager.getPinnedShortcuts()) {
            if (!pinned.isDeclaredInManifest() && !pinned.getId().startsWith(CALLS)) {
                ids.add(pinned.getId());
            }
        }
        return ids;
    }

    /** The chats with a pinned shortcut. */
    static Set<String> pinned(Context context) {
        return new LinkedHashSet<>(pinnedIds(context.getSystemService(ShortcutManager.class)));
    }

    /** False if the system refused: it does when asked too often from the background. */
    private static boolean update(ShortcutManager manager, List<ShortcutInfo> shortcuts) {
        try {
            return shortcuts.isEmpty() || manager.updateShortcuts(shortcuts);
        } catch (RuntimeException e) {
            return false;
        }
    }

    /** The pinned shortcut of a chat takes the name and picture it has now. */
    static void rename(Context context, JSONObject chat) {
        ShortcutManager manager = context.getSystemService(ShortcutManager.class);
        String conv = chat.optString("conv");
        if (!pinnedIds(manager).contains(conv)) {
            return;
        }
        ShortcutInfo.Builder shortcut = info(context, conv, chat.optString("name"),
                picture(chat.optString("avatar")));
        bind(shortcut, SEND, chat.optBoolean("group"));
        update(manager, Collections.singletonList(shortcut.build()));
    }

    /**
     * A shortcut the user pinned cannot be removed: it loses the chat's name and picture. With
     * null, every one. False while one of them still has them.
     */
    static boolean unname(Context context, List<String> convs) {
        if (convs != null && convs.isEmpty()) {
            return true;
        }
        ShortcutManager manager = context.getSystemService(ShortcutManager.class);
        PersistableBundle nobody = new PersistableBundle();
        nobody.putBoolean(PLAIN, true);
        List<ShortcutInfo> plain = new ArrayList<>();
        try {
            for (ShortcutInfo pinned : manager.getPinnedShortcuts()) {
                String id = pinned.getId();
                PersistableBundle extras = pinned.getExtras();
                if (pinned.isDeclaredInManifest() || id.startsWith(CALLS)
                        || extras != null && extras.getBoolean(PLAIN)
                        || convs != null && !convs.contains(id)) {
                    continue;
                }
                plain.add(info(context, id, "", null).setExtras(nobody).build());
            }
        } catch (RuntimeException e) {
            return false;
        }
        return update(manager, plain);
    }

    /** Chats that were hidden: the launcher keeps nothing of them. */
    static boolean forget(Context context, String[] convs) {
        if (convs.length == 0) {
            return true;
        }
        ShortcutManager manager = context.getSystemService(ShortcutManager.class);
        List<String> ids = Arrays.asList(convs);
        return HomeSurfaces.finish(() -> unname(context, ids), () -> {
            if (Build.VERSION.SDK_INT >= 30) {
                manager.removeLongLivedShortcuts(ids);
            }
            return true;
        }, () -> {
            manager.removeDynamicShortcuts(ids);
            return true;
        });
    }

    /** Signed out, or locked: no chat's name stays with the launcher. False if one may. */
    static boolean clear(Context context) {
        ShortcutManager manager = context.getSystemService(ShortcutManager.class);
        return HomeSurfaces.finish(() -> unname(context, null), () -> {
            removeKept(manager);
            return true;
        }, () -> {
            manager.removeAllDynamicShortcuts();
            return true;
        });
    }

    /** What the system keeps beyond the dynamic list. */
    private static void removeKept(ShortcutManager manager) {
        if (Build.VERSION.SDK_INT >= 30) {
            List<String> ids = new ArrayList<>();
            for (ShortcutInfo shortcut : manager.getShortcuts(
                    ShortcutManager.FLAG_MATCH_DYNAMIC | ShortcutManager.FLAG_MATCH_CACHED
                            | ShortcutManager.FLAG_MATCH_PINNED)) {
                // The system refuses to remove one of the manifest's, pinned or not.
                if (!shortcut.isDeclaredInManifest() && !shortcut.getId().startsWith(CALLS)) {
                    ids.add(shortcut.getId());
                }
            }
            if (!ids.isEmpty()) {
                // Not disabled: the same chat's shortcut may be published again.
                manager.removeLongLivedShortcuts(ids);
            }
        }
    }
}
