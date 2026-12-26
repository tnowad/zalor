package io.github.tnowad.zalor;

import android.app.PendingIntent;
import android.appwidget.AppWidgetManager;
import android.appwidget.AppWidgetProvider;
import android.appwidget.AppWidgetProviderInfo;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.net.Uri;
import android.view.View;
import android.widget.RemoteViews;

import org.json.JSONObject;

/**
 * One chat on the home screen: its picture, name and unread count. A chat that is hidden, gone,
 * another account's, or any chat while there is an app passcode, draws as a plain "Chat" that
 * opens the app.
 */
public final class ChatWidget extends AppWidgetProvider {
    /** The launcher placed the widget "Add chat widget" asked for. Ours only: not exported. */
    static final String ACTION_PINNED = "io.github.tnowad.zalor.widget.PINNED";

    static void update(Context context) {
        AppWidgetManager manager = AppWidgetManager.getInstance(context);
        if (manager == null) {
            return;
        }
        int[] ids = manager.getAppWidgetIds(new ComponentName(context, ChatWidget.class));
        for (int id : ids) {
            manager.updateAppWidget(id, views(context, id));
        }
        if (ids.length > 0) {
            ChatsWidget.watchAge(context);
        }
    }

    /** Whether that is a widget of this kind. */
    static boolean isOurs(Context context, int id) {
        AppWidgetManager manager = AppWidgetManager.getInstance(context);
        AppWidgetProviderInfo info = manager == null ? null : manager.getAppWidgetInfo(id);
        return info != null && info.provider.equals(new ComponentName(context, ChatWidget.class));
    }

    /** Puts the chat on the widget. */
    static void place(Context context, int id, String conv) {
        HomeSurfaces.store(context).edit()
                .putString(HomeSurfaces.WIDGET_CHAT + id, conv)
                .putString(HomeSurfaces.WIDGET_ACCOUNT + id,
                        HomeSurfaces.data(context).optString("account"))
                .apply();
        AppWidgetManager.getInstance(context).updateAppWidget(id, views(context, id));
    }

    @Override
    public void onReceive(Context context, Intent intent) {
        if (ACTION_PINNED.equals(intent.getAction())) {
            int id = intent.getIntExtra(AppWidgetManager.EXTRA_APPWIDGET_ID,
                    AppWidgetManager.INVALID_APPWIDGET_ID);
            String conv = intent.getStringExtra(Notify.EXTRA_CONV);
            if (conv != null && isOurs(context, id)) {
                place(context, id, conv);
            }
            return;
        }
        super.onReceive(context, intent);
    }

    @Override
    public void onUpdate(Context context, AppWidgetManager manager, int[] ids) {
        for (int id : ids) {
            manager.updateAppWidget(id, views(context, id));
        }
        ChatsWidget.watchAge(context);
    }

    @Override
    public void onDeleted(Context context, int[] ids) {
        SharedPreferences.Editor editor = HomeSurfaces.store(context).edit();
        for (int id : ids) {
            editor.remove(HomeSurfaces.WIDGET_CHAT + id)
                    .remove(HomeSurfaces.WIDGET_ACCOUNT + id);
        }
        editor.apply();
    }

    private static RemoteViews views(Context context, int id) {
        SharedPreferences store = HomeSurfaces.store(context);
        JSONObject data = HomeSurfaces.data(context);
        String conv = store.getString(HomeSurfaces.WIDGET_CHAT + id, "");
        JSONObject chat = null;
        if (data.optBoolean("signedIn") && !data.optBoolean("locked")
                && data.optString("account")
                        .equals(store.getString(HomeSurfaces.WIDGET_ACCOUNT + id, ""))) {
            chat = HomeSurfaces.chat(data, "placed", conv);
            if (chat == null) {
                chat = HomeSurfaces.chat(data, "chats", conv);
            }
        }
        RemoteViews views = new RemoteViews(context.getPackageName(), R.layout.widget_chat);
        String name = chat == null
                ? HomeSurfaces.word(context, data, "chat", R.string.home_chat)
                : chat.optString("name");
        int unread = chat == null ? 0 : chat.optInt("unread");
        views.setImageViewBitmap(R.id.avatar, HomeSurfaces.avatar(context,
                chat == null ? "" : chat.optString("avatar"),
                chat == null ? "" : name, 48));
        views.setTextViewText(R.id.name, name);
        views.setTextViewText(R.id.badge, String.valueOf(unread));
        views.setViewVisibility(R.id.badge, unread > 0 ? View.VISIBLE : View.GONE);
        String said = unread > 0
                ? HomeSurfaces.word(context, data, "rowUnread", R.string.home_row_unread)
                        .replace("{name}", name).replace("{n}", String.valueOf(unread))
                : name;
        long at = HomeSurfaces.updatedAt(context);
        boolean old = chat != null && (!data.optBoolean("connected")
                || HomeRules.stale(System.currentTimeMillis(), at));
        String age = old
                ? HomeSurfaces.word(context, data, "updated", R.string.home_updated)
                        .replace("{t}", HomeSurfaces.time(context, at, true))
                : "";
        views.setTextViewText(R.id.age, age);
        views.setViewVisibility(R.id.age, old ? View.VISIBLE : View.GONE);
        views.setContentDescription(R.id.widget, old ? said + ", " + age : said);
        Intent open = chat == null
                ? new Intent(context, ZalorActivity.class)
                        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_SINGLE_TOP)
                : Notify.openChat(context, conv)
                        .setData(Uri.fromParts("zalor-widget", conv, null));
        views.setOnClickPendingIntent(R.id.widget, PendingIntent.getActivity(context, id, open,
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT));
        return views;
    }
}
