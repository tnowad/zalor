package io.github.tnowad.zalor;

import android.service.quicksettings.Tile;

import org.json.JSONObject;

/**
 * Whether zalor is connected and how many messages are unread, hidden chats not counted and no
 * name shown. A tap opens the app.
 */
public final class StatusTile extends HomeTile {
    @Override
    void draw(Tile tile) {
        JSONObject data = HomeSurfaces.data(this);
        boolean running = HomeSurfaces.running();
        boolean connected = running && data.optBoolean("connected");
        String line;
        if (!running) {
            // What was last known may be long out of date: not shown as if it were now.
            line = HomeSurfaces.word(this, data, "openToRefresh", R.string.home_open_to_refresh);
        } else if (!data.optBoolean("signedIn")) {
            line = HomeSurfaces.word(this, data, "signedOut", R.string.widget_open);
        } else if (!connected) {
            line = HomeSurfaces.word(this, data, "notConnected", R.string.home_not_connected);
        } else {
            line = data.optString("headline");
        }
        tile.setState(connected ? Tile.STATE_ACTIVE : Tile.STATE_INACTIVE);
        say(tile, "zalor", line);
    }

    @Override
    public void onClick() {
        open();
    }
}
