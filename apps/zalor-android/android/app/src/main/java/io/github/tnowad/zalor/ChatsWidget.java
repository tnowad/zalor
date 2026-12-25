package io.github.tnowad.zalor;

import android.app.PendingIntent;
import android.appwidget.AppWidgetManager;
import android.appwidget.AppWidgetProvider;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.net.Uri;
import android.view.View;
import android.widget.RemoteViews;

/**
 * The home-screen widget with the unread chats. It draws what the app last wrote (Rust decides
 * what may show: zalor_ui::home_view), so it works without the app's process.
 */
public final class ChatsWidget extends AppWidgetProvider {
    private static final String PREFERENCES = "widget";
    private static final int[] ROWS = {R.id.row0, R.id.row1, R.id.row2, R.id.row3};

    /** headline: the line under the name, in the app's language. */
    static void update(Context context, String headline, String[] convs, String[] names,
            int[] counts) {
        SharedPreferences.Editor editor =
                context.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE).edit().clear();
        editor.putString("headline", headline);
        for (int i = 0; i < convs.length && i < ROWS.length; i++) {
            editor.putString("conv" + i, convs[i])
                    .putString("name" + i, names[i])
                    .putInt("count" + i, counts[i]);
        }
        editor.apply();
        AppWidgetManager manager = AppWidgetManager.getInstance(context);
        if (manager == null) {
            return;
        }
        int[] ids = manager.getAppWidgetIds(new ComponentName(context, ChatsWidget.class));
        if (ids.length > 0) {
            manager.updateAppWidget(ids, views(context));
        }
    }

    @Override
    public void onUpdate(Context context, AppWidgetManager manager, int[] ids) {
        manager.updateAppWidget(ids, views(context));
    }

    private static RemoteViews views(Context context) {
        SharedPreferences data = context.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE);
        RemoteViews views = new RemoteViews(context.getPackageName(), R.layout.widget);
        views.setTextViewText(R.id.headline,
                data.getString("headline", context.getString(R.string.widget_open)));
        Intent app = new Intent(context, ZalorActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        views.setOnClickPendingIntent(R.id.widget, PendingIntent.getActivity(context, 0, app,
                PendingIntent.FLAG_IMMUTABLE));
        for (int i = 0; i < ROWS.length; i++) {
            String conv = data.getString("conv" + i, null);
            if (conv == null) {
                views.setViewVisibility(ROWS[i], View.GONE);
                continue;
            }
            views.setViewVisibility(ROWS[i], View.VISIBLE);
            views.setTextViewText(ROWS[i],
                    data.getString("name" + i, "") + "  (" + data.getInt("count" + i, 0) + ")");
            views.setOnClickPendingIntent(ROWS[i], PendingIntent.getActivity(context, 0,
                    Notify.openChat(context, conv)
                            .setData(Uri.fromParts("zalor-widget", conv, null)),
                    PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT));
        }
        return views;
    }
}
