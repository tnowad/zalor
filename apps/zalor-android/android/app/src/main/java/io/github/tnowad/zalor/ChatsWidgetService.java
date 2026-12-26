package io.github.tnowad.zalor;

import android.content.Context;
import android.content.Intent;
import android.widget.RemoteViews;
import android.widget.RemoteViewsService;

import org.json.JSONArray;
import org.json.JSONObject;

/** The chat-list widget's rows before Android 12, which takes them with the widget itself. */
public final class ChatsWidgetService extends RemoteViewsService {
    @Override
    public RemoteViewsFactory onGetViewFactory(Intent intent) {
        return new Rows(getApplicationContext());
    }

    private static final class Rows implements RemoteViewsFactory {
        private final Context context;
        private JSONObject data = new JSONObject();
        private JSONArray chats = new JSONArray();

        Rows(Context context) {
            this.context = context;
        }

        @Override
        public void onCreate() {}

        @Override
        public void onDataSetChanged() {
            data = HomeSurfaces.data(context);
            chats = ChatsWidget.chats(data);
        }

        @Override
        public void onDestroy() {}

        @Override
        public int getCount() {
            return chats.length();
        }

        @Override
        public RemoteViews getViewAt(int position) {
            JSONObject chat = chats.optJSONObject(position);
            return chat == null ? null : ChatsWidget.row(context, data, chat);
        }

        @Override
        public RemoteViews getLoadingView() {
            return null;
        }

        @Override
        public int getViewTypeCount() {
            return 1;
        }

        @Override
        public long getItemId(int position) {
            return position;
        }

        @Override
        public boolean hasStableIds() {
            return false;
        }
    }
}
