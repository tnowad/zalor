package io.github.tnowad.zalor;

import android.app.Activity;
import android.app.PendingIntent;
import android.app.StatusBarManager;
import android.appwidget.AppWidgetManager;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.ShortcutManager;
import android.graphics.Bitmap;
import android.graphics.BitmapShader;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Shader;
import android.graphics.drawable.Icon;
import android.net.Uri;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.text.format.DateFormat;
import android.util.Log;
import android.widget.Toast;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.Calendar;
import java.util.Date;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.function.BooleanSupplier;

/**
 * The widgets, the launcher's shortcuts and the Quick Settings tiles, filled from Rust
 * (src/notify/home.rs); {@link Notify} holds the one instance. What Rust gave last is kept in
 * the app's preferences, so that all of them can be drawn without the app running. Rust decides
 * what may be named (zalor_ui::home_view).
 */
public final class HomeSurfaces {
    private static final String PREFERENCES = "home";
    private static final String DATA = "data";
    private static final String AT = "at";
    private static final String SNOOZE_UNTIL = "snoozeUntil";
    private static final String SNOOZE_STEP = "snoozeStep";
    private static final String MESSAGE_TEXT = "messageText";
    /** Followed by a single-chat widget's id. */
    static final String WIDGET_CHAT = "chat.";
    static final String WIDGET_ACCOUNT = "account.";

    /** Rust is running in this process. */
    private static volatile boolean attached;

    private final Notify notify;
    private final Context context;
    /** What the launcher's recent chats were set from. */
    private String shortcuts;
    /** The account whose arrival already cancelled the last one's notifications. */
    private String cancelledFor;

    private static native void nativeAttach(HomeSurfaces surfaces);
    private static native void nativeSnooze(long until);

    HomeSurfaces(Notify notify, Context context) {
        this.notify = notify;
        this.context = context;
    }

    /** Gives Rust the object it calls. */
    void attach() {
        // The first widget kept chat names here; nothing reads them now.
        context.deleteSharedPreferences("widget");
        nativeAttach(this);
        attached = true;
        nativeSnooze(snoozeUntil(context));
    }

    static boolean running() {
        return attached && Notify.get() != null;
    }

    static SharedPreferences store(Context context) {
        return context.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE);
    }

    /** What Rust gave last; empty before the first time. */
    static JSONObject data(Context context) {
        try {
            return new JSONObject(store(context).getString(DATA, "{}"));
        } catch (JSONException e) {
            return new JSONObject();
        }
    }

    /** A word in the app's language, as Rust gave it last. */
    static String word(Context context, JSONObject data, String key, int fallback) {
        JSONObject words = data.optJSONObject("words");
        String word = words == null ? "" : words.optString(key);
        return word.isEmpty() ? context.getString(fallback) : word;
    }

    /** The chat of that list with this id, or null. */
    static JSONObject chat(JSONObject data, String list, String conv) {
        JSONArray chats = data.optJSONArray(list);
        for (int i = 0; chats != null && i < chats.length(); i++) {
            JSONObject chat = chats.optJSONObject(i);
            if (chat != null && chat.optString("conv").equals(conv)) {
                return chat;
            }
        }
        return null;
    }

    static long updatedAt(Context context) {
        return store(context).getLong(AT, 0);
    }

    /** "14:05", with the date when it is not today or always when asked. */
    static String time(Context context, long at, boolean dated) {
        Date date = new Date(at);
        String clock = DateFormat.getTimeFormat(context).format(date);
        Calendar then = Calendar.getInstance();
        then.setTimeInMillis(at);
        Calendar now = Calendar.getInstance();
        boolean today = then.get(Calendar.YEAR) == now.get(Calendar.YEAR)
                && then.get(Calendar.DAY_OF_YEAR) == now.get(Calendar.DAY_OF_YEAR);
        return today && !dated ? clock
                : DateFormat.getDateFormat(context).format(date) + " " + clock;
    }

    /** A round picture, or the name's first letter on a colour. */
    static Bitmap avatar(Context context, String path, String name, int dp) {
        int size = Math.round(dp * context.getResources().getDisplayMetrics().density);
        // The widgets' pictures travel to the launcher: kept small.
        size = Math.min(size, 96);
        Bitmap out = Bitmap.createBitmap(size, size, Bitmap.Config.ARGB_8888);
        Canvas canvas = new Canvas(out);
        Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG | Paint.FILTER_BITMAP_FLAG);
        Bitmap picture = path.isEmpty() ? null : Shortcuts.picture(path);
        float half = size / 2f;
        if (picture != null) {
            BitmapShader shader =
                    new BitmapShader(picture, Shader.TileMode.CLAMP, Shader.TileMode.CLAMP);
            float scale = (float) size / Math.min(picture.getWidth(), picture.getHeight());
            android.graphics.Matrix matrix = new android.graphics.Matrix();
            matrix.setScale(scale, scale);
            matrix.postTranslate((size - picture.getWidth() * scale) / 2,
                    (size - picture.getHeight() * scale) / 2);
            shader.setLocalMatrix(matrix);
            paint.setShader(shader);
            canvas.drawCircle(half, half, half, paint);
            return out;
        }
        paint.setColor(context.getColor(R.color.widget_accent));
        canvas.drawCircle(half, half, half, paint);
        if (!name.isEmpty()) {
            paint.setColor(0xFFFFFFFF);
            paint.setTextSize(size * 0.45f);
            paint.setTextAlign(Paint.Align.CENTER);
            String letter = name.substring(0, name.offsetByCodePoints(0, 1));
            canvas.drawText(letter, half, half - (paint.ascent() + paint.descent()) / 2, paint);
        }
        return out;
    }

    // ---- called from Rust -----------------------------------------------------------------------

    /**
     * What the home screen shows from now on (src/notify/home.rs, payload). False while a name
     * it should have taken off may still be there: Rust gives the same again.
     */
    public synchronized boolean home(String json) {
        JSONObject data;
        try {
            data = new JSONObject(json);
        } catch (JSONException e) {
            return true;
        }
        String account = data.optString("account");
        SharedPreferences preferences = notify.preferences();
        String before = preferences.getString("home_account", "");
        SharedPreferences.Editor editor = store(context).edit();
        // Another account, or none: the last one's chats stay nowhere.
        boolean left = !before.isEmpty() && !account.equals(before);
        if (left) {
            for (String key : store(context).getAll().keySet()) {
                if (key.startsWith(WIDGET_CHAT) || key.startsWith(WIDGET_ACCOUNT)) {
                    editor.remove(key);
                }
            }
        }
        String[] hidden = strings(data.optJSONArray("hidden"));
        if (!data.optBoolean("signedIn")) {
            editor.remove(SNOOZE_UNTIL).remove(SNOOZE_STEP).remove(MESSAGE_TEXT);
        }
        data.remove("hidden");
        editor.putString(DATA, data.toString());
        if (data.optBoolean("connected") || updatedAt(context) == 0) {
            editor.putLong(AT, System.currentTimeMillis());
        }
        // commit, not apply: the process may exit right after this, and a write still queued
        // would leave the names on the next drawing. Never on the main thread: Rust calls.
        editor.commit();
        boolean done = true;
        if (left) {
            // Once: this is given again while the shortcuts are refused.
            if (!account.equals(cancelledFor)) {
                if (cleanUp(notify::cancelAll)) {
                    cancelledFor = account;
                } else {
                    done = false;
                }
            }
            done &= Shortcuts.clear(context);
            shortcuts = null;
        }
        for (String conv : hidden) {
            done &= cleanUp(() -> notify.gone(conv));
        }
        done &= finish(() -> Shortcuts.forget(context, hidden),
                () -> cleanUp(() -> ChatsWidget.update(context),
                        () -> ChatWidget.update(context)),
                () -> recent(data), () -> placed(data));
        // Last: until the old account's things are gone, the next call takes them down again.
        if (done && !account.equals(before)) {
            preferences.edit().putString("home_account", account).commit();
            cancelledFor = null;
        }
        return done;
    }

    /** {@link HomeRules#each}, saying that a step failed; what it said may name a chat. */
    static boolean cleanUp(Runnable... steps) {
        return reported(HomeRules.each(steps));
    }

    /** {@link HomeRules#all}, the same way. */
    static boolean finish(BooleanSupplier... steps) {
        return reported(HomeRules.all(steps));
    }

    private static boolean reported(boolean done) {
        if (!done) {
            Log.w("zalor", "a home screen clean-up step is not done");
        }
        return done;
    }

    private boolean recent(JSONObject data) {
        JSONArray recent = data.optJSONArray("recent");
        String now = String.valueOf(recent) + data.optJSONObject("words");
        if (now.equals(shortcuts)) {
            return true;
        }
        boolean done = recent == null || recent.length() == 0
                ? Shortcuts.clear(context) : Shortcuts.set(context, data);
        if (done) {
            shortcuts = now;
        }
        return done;
    }

    /** The pinned shortcuts follow their chats' names, and lose them when Rust names none. */
    private boolean placed(JSONObject data) {
        List<String> gone = new ArrayList<>();
        for (String conv : strings(data.optJSONArray("asked"))) {
            JSONObject chat = chat(data, "placed", conv);
            if (chat == null) {
                gone.add(conv);
            } else {
                Shortcuts.rename(context, chat);
            }
        }
        return Shortcuts.unname(context, gone);
    }

    /** What this side keeps and can do (src/notify/home.rs, phone_state). */
    public String state() {
        Set<String> placed = new LinkedHashSet<>(Shortcuts.pinned(context));
        for (Map.Entry<String, ?> entry : store(context).getAll().entrySet()) {
            if (entry.getKey().startsWith(WIDGET_CHAT)) {
                placed.add(String.valueOf(entry.getValue()));
            }
        }
        JSONObject state = new JSONObject();
        try {
            state.put("placed", new JSONArray(placed));
            // Whose chats are on the home screen now.
            state.put("account", notify.preferences().getString("home_account", ""));
            state.put("messageText", store(context).getBoolean(MESSAGE_TEXT, false));
            state.put("snoozeUntil", snoozeUntil(context));
            AppWidgetManager widgets = AppWidgetManager.getInstance(context);
            state.put("pinWidgets", widgets != null && widgets.isRequestPinAppWidgetSupported());
            ShortcutManager manager = context.getSystemService(ShortcutManager.class);
            state.put("pinShortcuts", manager.isRequestPinShortcutSupported());
            state.put("addTiles", Build.VERSION.SDK_INT >= 33);
        } catch (JSONException e) {
            return "{}";
        }
        return state.toString();
    }

    /** What a screen of the app asked for (src/notify/home.rs, request_json). */
    public void request(String json) {
        try {
            JSONObject request = new JSONObject(json);
            switch (request.getString("what")) {
                case "messageText":
                    store(context).edit()
                            .putBoolean(MESSAGE_TEXT, request.getBoolean("on")).commit();
                    break;
                case "unmute":
                    setSnooze(context, HomeRules.MUTE_OFF, 0);
                    break;
                case "list":
                    refused(pinWidget(ChatsWidget.class, null));
                    break;
                case "pin":
                    pin(request.getString("kind"), request.getJSONObject("chat"));
                    break;
                case "tile":
                    addTile("mute".equals(request.getString("tile")));
                    break;
                default:
                    break;
            }
        } catch (JSONException e) {
            // Not a request of ours.
        }
    }

    private void pin(String kind, JSONObject chat) {
        if ("widget".equals(kind)) {
            String conv = chat.optString("conv");
            Intent placed = new Intent(context, ChatWidget.class)
                    .setAction(ChatWidget.ACTION_PINNED)
                    .setData(Uri.fromParts("zalor-widget", conv, null))
                    .putExtra(Notify.EXTRA_CONV, conv);
            // Mutable: the launcher adds the new widget's id. Explicit and not exported.
            PendingIntent done = PendingIntent.getBroadcast(context, 0, placed,
                    PendingIntent.FLAG_UPDATE_CURRENT
                            | (Build.VERSION.SDK_INT >= 31 ? PendingIntent.FLAG_MUTABLE : 0));
            refused(pinWidget(ChatWidget.class, done));
        } else {
            refused(Shortcuts.pin(context, chat));
        }
    }

    private boolean pinWidget(Class<?> provider, PendingIntent done) {
        AppWidgetManager manager = AppWidgetManager.getInstance(context);
        try {
            return manager != null && manager.requestPinAppWidget(
                    new ComponentName(context, provider), null, done);
        } catch (RuntimeException e) {
            return false;
        }
    }

    private void refused(boolean accepted) {
        if (accepted) {
            return;
        }
        String words = word(context, data(context), "pinRefused", R.string.home_pin_refused);
        new Handler(Looper.getMainLooper())
                .post(() -> Toast.makeText(context, words, Toast.LENGTH_LONG).show());
    }

    private void addTile(boolean mute) {
        Activity activity = notify.activity();
        if (Build.VERSION.SDK_INT < 33 || activity == null) {
            return;
        }
        ComponentName tile = new ComponentName(context, mute ? MuteTile.class : StatusTile.class);
        String label = mute
                ? word(context, data(context), "muteTile", R.string.tile_mute) : "zalor";
        Icon icon = Icon.createWithResource(context,
                mute ? R.drawable.ic_tile_mute : R.drawable.ic_notify);
        try {
            activity.getSystemService(StatusBarManager.class).requestAddTileService(
                    tile, label, icon, activity.getMainExecutor(), result -> {});
        } catch (RuntimeException e) {
            refused(false);
        }
    }

    // ---- the mute tile --------------------------------------------------------------------------

    static long snoozeUntil(Context context) {
        long until = store(context).getLong(SNOOZE_UNTIL, 0);
        return until > System.currentTimeMillis() ? until : 0;
    }

    static int snoozeStep(Context context) {
        return snoozeUntil(context) == 0
                ? HomeRules.MUTE_OFF : store(context).getInt(SNOOZE_STEP, HomeRules.MUTE_OFF);
    }

    static void setSnooze(Context context, int step, long until) {
        store(context).edit().putInt(SNOOZE_STEP, step).putLong(SNOOZE_UNTIL, until).apply();
        if (running()) {
            nativeSnooze(until);
        }
    }

    private static String[] strings(JSONArray array) {
        String[] out = new String[array == null ? 0 : array.length()];
        for (int i = 0; i < out.length; i++) {
            out[i] = array.optString(i);
        }
        return out;
    }
}
