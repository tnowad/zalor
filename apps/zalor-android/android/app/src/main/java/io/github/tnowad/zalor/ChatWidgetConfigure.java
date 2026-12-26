package io.github.tnowad.zalor;

import android.app.Activity;
import android.appwidget.AppWidgetManager;
import android.content.Intent;
import android.os.Bundle;
import android.view.View;
import android.view.ViewGroup;
import android.widget.BaseAdapter;
import android.widget.ImageView;
import android.widget.ListView;
import android.widget.TextView;

import org.json.JSONArray;
import org.json.JSONObject;

/**
 * Picks the chat of a single-chat widget, from the chats the app last wrote. The launcher starts
 * it, so it is exported: it acts only on a widget of ours, and hands nothing back but the
 * widget's id.
 */
public final class ChatWidgetConfigure extends Activity {
    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        setResult(RESULT_CANCELED);
        int id;
        // Another app's extras may hold what cannot be unpacked, which throws.
        try {
            id = getIntent().getIntExtra(AppWidgetManager.EXTRA_APPWIDGET_ID,
                    AppWidgetManager.INVALID_APPWIDGET_ID);
        } catch (RuntimeException e) {
            id = AppWidgetManager.INVALID_APPWIDGET_ID;
        }
        if (!ChatWidget.isOurs(this, id)) {
            finish();
            return;
        }
        setContentView(R.layout.widget_configure);
        JSONObject data = HomeSurfaces.data(this);
        JSONArray chats = ChatsWidget.chats(data);
        this.<TextView>findViewById(R.id.title).setText(
                HomeSurfaces.word(this, data, "chooseChat", R.string.home_choose_chat));
        TextView empty = findViewById(R.id.empty);
        empty.setText(data.optBoolean("locked")
                ? HomeSurfaces.word(this, data, "locked", R.string.home_locked)
                : HomeSurfaces.word(this, data, "openToRefresh", R.string.widget_open));
        ListView list = findViewById(R.id.list);
        list.setEmptyView(empty);
        list.setAdapter(new Chats(chats));
        int widget = id;
        list.setOnItemClickListener((parent, view, position, row) -> {
            JSONObject chat = chats.optJSONObject(position);
            if (chat == null) {
                return;
            }
            ChatWidget.place(this, widget, chat.optString("conv"));
            setResult(RESULT_OK,
                    new Intent().putExtra(AppWidgetManager.EXTRA_APPWIDGET_ID, widget));
            finish();
        });
    }

    private final class Chats extends BaseAdapter {
        private final JSONArray chats;

        Chats(JSONArray chats) {
            this.chats = chats;
        }

        @Override
        public int getCount() {
            return chats.length();
        }

        @Override
        public Object getItem(int position) {
            return chats.optJSONObject(position);
        }

        @Override
        public long getItemId(int position) {
            return position;
        }

        @Override
        public View getView(int position, View reused, ViewGroup parent) {
            View row = reused != null ? reused
                    : getLayoutInflater().inflate(R.layout.widget_pick_row, parent, false);
            JSONObject chat = chats.optJSONObject(position);
            String name = chat.optString("name");
            row.<ImageView>findViewById(R.id.avatar).setImageBitmap(HomeSurfaces.avatar(
                    ChatWidgetConfigure.this, chat.optString("avatar"), name, 40));
            row.<TextView>findViewById(R.id.name).setText(name);
            return row;
        }
    }
}
