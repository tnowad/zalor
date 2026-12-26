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
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.drawable.Drawable;
import android.graphics.drawable.Icon;
import android.net.Uri;
import android.os.Build;
import android.os.PersistableBundle;

import org.json.JSONArray;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.HashSet;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Set;

/**
 * The recent chats as dynamic shortcuts: in the launcher's long-press menu, as direct share
 * targets (res/xml/shortcuts.xml) and as the system's "conversations". And the ones the user
 * pins: a chat, or a call to it, which asks before it calls. Rust says which chats
 * (zalor_ui::home_view): none while there is an app lock, never a hidden one.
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
    static final String CHAT = "chat";
    /** A call shortcut's id is its kind, a colon and the chat's id. */
    private static final String CALL = "call";
    private static final String VIDEO = "video";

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

    private static String id(String kind, String conv) {
        return CHAT.equals(kind) ? conv : kind + ":" + conv;
    }

    private static String kindOf(String id) {
        if (id.startsWith(CALL + ":")) {
            return CALL;
        }
        return id.startsWith(VIDEO + ":") ? VIDEO : CHAT;
    }

    private static String convOf(String id) {
        String kind = kindOf(id);
        return CHAT.equals(kind) ? id : id.substring(kind.length() + 1);
    }

    /** name: empty once the chat may no longer be named. */
    private static ShortcutInfo.Builder info(Context context, JSONObject data, String kind,
            String conv, String name, Bitmap picture) {
        boolean chat = CHAT.equals(kind);
        Intent intent = chat ? Notify.openChat(context, conv).setAction(Intent.ACTION_VIEW)
                // A link Rust reads (home_view::shortcut_link): it only asks.
                : new Intent(Intent.ACTION_VIEW, Uri.parse("zalor://" + kind + "/" + conv),
                        context, ZalorActivity.class)
                        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK
                                | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        String label = name.isEmpty() ? "zalor" : name;
        if (!chat && !name.isEmpty()) {
            boolean video = VIDEO.equals(kind);
            label = HomeSurfaces.word(context, data, video ? "videoLabel" : "callLabel",
                    video ? R.string.home_video_label : R.string.home_call_label)
                    .replace("{name}", name);
        }
        Icon icon = picture != null
                ? Icon.createWithAdaptiveBitmap(chat ? picture : badged(context, picture, kind))
                : Icon.createWithResource(context, R.mipmap.ic_launcher);
        ShortcutInfo.Builder builder = new ShortcutInfo.Builder(context, id(kind, conv))
                .setShortLabel(label)
                .setLongLabel(label)
                .setIcon(icon)
                .setIntent(intent);
        if (chat) {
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
        }
        return builder;
    }

    private static void bind(ShortcutInfo.Builder builder, String capability, boolean group) {
        Set<String> categories = new HashSet<>();
        categories.add(CATEGORY);
        categories.add(capability);
        builder.setCategories(categories);
        if (group) {
            String parameter = SEND.equals(capability)
                    ? "message.recipient.@type" : "message.sender.@type";
            PersistableBundle extras = new PersistableBundle();
            extras.putStringArray(capability, new String[] {parameter});
            extras.putStringArray(capability + "/" + parameter, new String[] {"Audience"});
            builder.setExtras(extras);
        }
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

    /** The chat's picture with a phone or camera on it, inside what a launcher's mask leaves. */
    private static Bitmap badged(Context context, Bitmap picture, String kind) {
        Bitmap out = Bitmap.createScaledBitmap(picture, PICTURE, PICTURE, true)
                .copy(Bitmap.Config.ARGB_8888, true);
        Canvas canvas = new Canvas(out);
        Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
        paint.setColor(context.getColor(R.color.widget_accent));
        float centre = PICTURE * 0.62f;
        float radius = PICTURE * 0.14f;
        canvas.drawCircle(centre, centre, radius, paint);
        Drawable symbol = context.getDrawable(
                VIDEO.equals(kind) ? R.drawable.ic_call_camera : R.drawable.ic_shortcut_call);
        int half = Math.round(radius * 0.65f);
        symbol.setBounds((int) centre - half, (int) centre - half,
                (int) centre + half, (int) centre + half);
        symbol.setTint(0xFFFFFFFF);
        symbol.draw(canvas);
        return out;
    }

    /** A chat that just wrote, for its notification. */
    @TargetApi(30)
    static void push(Context context, String conv, String name, Bitmap picture) {
        ShortcutManager manager = context.getSystemService(ShortcutManager.class);
        try {
            JSONObject data = HomeSurfaces.data(context);
            ShortcutInfo.Builder shortcut = info(context, data, CHAT, conv, name, picture);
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
            ShortcutInfo.Builder shortcut = info(context, data, CHAT, chat.optString("conv"),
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

    /** Asks the launcher to put it on the home screen. */
    static boolean pin(Context context, JSONObject data, String kind, JSONObject chat) {
        ShortcutManager manager = context.getSystemService(ShortcutManager.class);
        String conv = chat.optString("conv");
        String name = chat.optString("name");
        if (!CHAT.equals(kind) && !CALL.equals(kind) && !VIDEO.equals(kind)) {
            return false;
        }
        Bitmap picture = picture(chat.optString("avatar"));
        if (picture == null && !CHAT.equals(kind)) {
            picture = HomeSurfaces.avatar(context, "", name, 72);
        }
        try {
            return manager.isRequestPinShortcutSupported() && manager.requestPinShortcut(
                    info(context, data, kind, conv, name, picture).build(), null);
        } catch (RuntimeException e) {
            return false;
        }
    }

    /** The ids of what the user pinned. */
    private static List<String> pinnedIds(ShortcutManager manager) {
        List<String> ids = new ArrayList<>();
        for (ShortcutInfo pinned : manager.getPinnedShortcuts()) {
            if (!pinned.isDeclaredInManifest()) {
                ids.add(pinned.getId());
            }
        }
        return ids;
    }

    /** The chats with a pinned shortcut. */
    static Set<String> pinned(Context context) {
        Set<String> convs = new LinkedHashSet<>();
        for (String id : pinnedIds(context.getSystemService(ShortcutManager.class))) {
            convs.add(convOf(id));
        }
        return convs;
    }

    private static void update(ShortcutManager manager, List<ShortcutInfo> shortcuts) {
        if (!shortcuts.isEmpty()) {
            try {
                manager.updateShortcuts(shortcuts);
            } catch (RuntimeException e) {
                // Rate limited in the background.
            }
        }
    }

    /** The pinned shortcuts of a chat take the name and picture it has now. */
    static void rename(Context context, JSONObject data, JSONObject chat) {
        ShortcutManager manager = context.getSystemService(ShortcutManager.class);
        String conv = chat.optString("conv");
        List<ShortcutInfo> named = new ArrayList<>();
        for (String id : pinnedIds(manager)) {
            if (convOf(id).equals(conv)) {
                ShortcutInfo.Builder shortcut = info(context, data, kindOf(id), conv,
                        chat.optString("name"), picture(chat.optString("avatar")));
                if (CHAT.equals(kindOf(id))) {
                    bind(shortcut, SEND, chat.optBoolean("group"));
                }
                named.add(shortcut.build());
            }
        }
        update(manager, named);
    }

    /**
     * A shortcut the user pinned cannot be removed: it loses the chat's name and picture. With
     * null, every one.
     */
    static void unname(Context context, List<String> convs) {
        if (convs != null && convs.isEmpty()) {
            return;
        }
        ShortcutManager manager = context.getSystemService(ShortcutManager.class);
        List<ShortcutInfo> plain = new ArrayList<>();
        for (String id : pinnedIds(manager)) {
            String conv = convOf(id);
            if (convs == null || convs.contains(conv)) {
                plain.add(info(context, new JSONObject(), kindOf(id), conv, "", null).build());
            }
        }
        update(manager, plain);
    }

    /** Chats that were hidden: the launcher keeps nothing of them. */
    static void forget(Context context, String[] convs) {
        if (convs.length == 0) {
            return;
        }
        ShortcutManager manager = context.getSystemService(ShortcutManager.class);
        List<String> chats = new ArrayList<>();
        List<String> ids = new ArrayList<>();
        for (String conv : convs) {
            chats.add(conv);
            ids.add(id(CHAT, conv));
            ids.add(id(CALL, conv));
            ids.add(id(VIDEO, conv));
        }
        unname(context, chats);
        if (Build.VERSION.SDK_INT >= 30) {
            manager.removeLongLivedShortcuts(ids);
        }
        manager.removeDynamicShortcuts(ids);
    }

    /** Signed out, or locked: no chat's name stays with the launcher. */
    static void clear(Context context) {
        ShortcutManager manager = context.getSystemService(ShortcutManager.class);
        unname(context, null);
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
