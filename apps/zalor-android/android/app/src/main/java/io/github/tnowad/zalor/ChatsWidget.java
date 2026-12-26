package io.github.tnowad.zalor;

import android.app.AlarmManager;
import android.app.PendingIntent;
import android.appwidget.AppWidgetManager;
import android.appwidget.AppWidgetProvider;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.net.Uri;
import android.os.Build;
import android.view.View;
import android.widget.RemoteViews;

import org.json.JSONArray;
import org.json.JSONObject;

/**
 * The home-screen widget with the chat list. It draws what the app last wrote
 * ({@link HomeSurfaces}), so it works without the app's process, and says how old that is.
 */
public final class ChatsWidget extends AppWidgetProvider {
    /** The data has grown old: draw again, saying so. */
    static final String ACTION_STALE = "io.github.tnowad.zalor.widget.STALE";

    static void update(Context context) {
        AppWidgetManager manager = AppWidgetManager.getInstance(context);
        if (manager == null) {
            return;
        }
        int[] ids = manager.getAppWidgetIds(new ComponentName(context, ChatsWidget.class));
        for (int id : ids) {
            manager.updateAppWidget(id, views(context, id));
        }
        if (ids.length > 0) {
            if (Build.VERSION.SDK_INT < 31) {
                manager.notifyAppWidgetViewDataChanged(ids, R.id.list);
            }
            watchAge(context);
        }
    }

    /** Draws again once what is shown is old: no updates come from a process that is gone. */
    static void watchAge(Context context) {
        long at = HomeSurfaces.updatedAt(context);
        long due = at + HomeRules.STALE_MS;
        if (at == 0 || due <= System.currentTimeMillis()) {
            return;
        }
        Intent intent = new Intent(context, ChatsWidget.class).setAction(ACTION_STALE);
        // Not exact and no wake-up: the next time the phone is looked at is soon enough.
        context.getSystemService(AlarmManager.class).set(AlarmManager.RTC, due,
                PendingIntent.getBroadcast(context, 0, intent,
                        PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT));
    }

    @Override
    public void onReceive(Context context, Intent intent) {
        if (ACTION_STALE.equals(intent.getAction())) {
            update(context);
            ChatWidget.update(context);
            return;
        }
        super.onReceive(context, intent);
    }

    @Override
    public void onUpdate(Context context, AppWidgetManager manager, int[] ids) {
        for (int id : ids) {
            manager.updateAppWidget(id, views(context, id));
        }
        watchAge(context);
    }

    /** The rows that may show: none signed out or with an app passcode. */
    static JSONArray chats(JSONObject data) {
        JSONArray chats = data.optJSONArray("chats");
        boolean shown = data.optBoolean("signedIn") && !data.optBoolean("locked");
        return shown && chats != null ? chats : new JSONArray();
    }

    /** The count, and how old it is. */
    private static String status(Context context, JSONObject data) {
        long at = HomeSurfaces.updatedAt(context);
        if (at == 0) {
            return context.getString(R.string.widget_open);
        }
        String headline = data.optString("headline");
        if (!data.optBoolean("signedIn")) {
            return headline;
        }
        String age;
        if (HomeRules.stale(System.currentTimeMillis(), at)) {
            age = HomeSurfaces.word(context, data, "stale", R.string.home_stale)
                    .replace("{t}", HomeSurfaces.time(context, at, true));
        } else if (!data.optBoolean("connected")) {
            age = HomeSurfaces.word(context, data, "offline", R.string.home_offline)
                    .replace("{t}", HomeSurfaces.time(context, at, true));
        } else {
            age = HomeSurfaces.word(context, data, "updated", R.string.home_updated)
                    .replace("{t}", HomeSurfaces.time(context, at, false));
        }
        return headline + " \u00B7 " + age;
    }

    private static String empty(Context context, JSONObject data) {
        if (HomeSurfaces.updatedAt(context) == 0) {
            return context.getString(R.string.widget_open);
        }
        if (!data.optBoolean("signedIn")) {
            return HomeSurfaces.word(context, data, "signedOut", R.string.widget_open);
        }
        if (data.optBoolean("locked")) {
            return HomeSurfaces.word(context, data, "locked", R.string.home_locked);
        }
        return data.optBoolean("counted")
                ? HomeSurfaces.word(context, data, "empty", R.string.home_empty)
                : HomeSurfaces.word(context, data, "openToRefresh", R.string.widget_open);
    }

    static RemoteViews row(Context context, JSONObject data, JSONObject chat) {
        RemoteViews row = new RemoteViews(context.getPackageName(), R.layout.widget_row);
        String conv = chat.optString("conv");
        String name = chat.optString("name");
        int unread = chat.optInt("unread");
        long time = chat.optLong("time");
        String text = chat.optString("text");
        row.setImageViewBitmap(R.id.avatar,
                HomeSurfaces.avatar(context, chat.optString("avatar"), name, 36));
        row.setTextViewText(R.id.name, name);
        row.setTextViewText(R.id.text, text);
        row.setViewVisibility(R.id.text, text.isEmpty() ? View.GONE : View.VISIBLE);
        String when = time > 0 ? HomeSurfaces.time(context, time, false) : "";
        row.setTextViewText(R.id.time, when);
        row.setTextViewText(R.id.badge, String.valueOf(unread));
        row.setViewVisibility(R.id.badge, unread > 0 ? View.VISIBLE : View.GONE);
        String said = unread > 0
                ? HomeSurfaces.word(context, data, "rowUnread", R.string.home_row_unread)
                        .replace("{name}", name).replace("{n}", String.valueOf(unread))
                : name;
        row.setContentDescription(R.id.row,
                said + ", " + when + (text.isEmpty() ? "" : ", " + text));
        // Added to the list's template, which holds our token (Notify.openChat).
        row.setOnClickFillInIntent(R.id.row, new Intent()
                .setData(Uri.fromParts("zalor-conv", conv, null))
                .putExtra(Notify.EXTRA_CONV, conv));
        return row;
    }

    private static RemoteViews views(Context context, int id) {
        JSONObject data = HomeSurfaces.data(context);
        RemoteViews views = new RemoteViews(context.getPackageName(), R.layout.widget);
        views.setTextViewText(R.id.headline, status(context, data));
        views.setTextViewText(R.id.empty, empty(context, data));
        Intent app = new Intent(context, ZalorActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        PendingIntent open = PendingIntent.getActivity(context, 0, app,
                PendingIntent.FLAG_IMMUTABLE);
        views.setOnClickPendingIntent(R.id.header, open);
        views.setOnClickPendingIntent(R.id.empty, open);
        Intent write = new Intent(app).setAction(Intent.ACTION_VIEW)
                .setData(Uri.parse("zalor://new"));
        views.setOnClickPendingIntent(R.id.new_message, PendingIntent.getActivity(context, 0,
                write, PendingIntent.FLAG_IMMUTABLE));
        views.setContentDescription(R.id.new_message, HomeSurfaces.word(context, data,
                "newMessage", R.string.shortcut_new_message));

        if (Build.VERSION.SDK_INT >= 31) {
            RemoteViews.RemoteCollectionItems.Builder items =
                    new RemoteViews.RemoteCollectionItems.Builder().setViewTypeCount(1);
            JSONArray chats = chats(data);
            for (int i = 0; i < chats.length(); i++) {
                JSONObject chat = chats.optJSONObject(i);
                items.addItem(i, row(context, data, chat));
            }
            views.setRemoteAdapter(R.id.list, items.build());
        } else {
            views.setRemoteAdapter(R.id.list,
                    new Intent(context, ChatsWidgetService.class)
                            .setData(Uri.parse("zalor-widget:" + id)));
        }
        views.setEmptyView(R.id.list, R.id.empty);
        // Mutable: a row adds its chat. The activity is named, so the intent goes nowhere else.
        Intent template = Notify.openChat(context, "").setData(null);
        template.removeExtra(Notify.EXTRA_CONV);
        views.setPendingIntentTemplate(R.id.list, PendingIntent.getActivity(context, 1, template,
                PendingIntent.FLAG_UPDATE_CURRENT
                        | (Build.VERSION.SDK_INT >= 31 ? PendingIntent.FLAG_MUTABLE : 0)));
        return views;
    }
}
