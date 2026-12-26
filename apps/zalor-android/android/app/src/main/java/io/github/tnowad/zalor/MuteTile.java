package io.github.tnowad.zalor;

import android.service.quicksettings.Tile;

import org.json.JSONObject;

import java.util.Calendar;

/**
 * Mutes message notifications for an hour, then until morning, then not. The time is kept in
 * preferences, so it needs no running app; calls still ring. Signed out, a tap opens the app.
 */
public final class MuteTile extends HomeTile {
    @Override
    void draw(Tile tile) {
        JSONObject data = HomeSurfaces.data(this);
        String label = HomeSurfaces.word(this, data, "muteTile", R.string.tile_mute);
        int step = HomeSurfaces.snoozeStep(this);
        tile.setState(!data.optBoolean("signedIn") ? Tile.STATE_INACTIVE
                : step == HomeRules.MUTE_OFF ? Tile.STATE_INACTIVE : Tile.STATE_ACTIVE);
        String line;
        if (step == HomeRules.MUTE_HOUR) {
            line = HomeSurfaces.word(this, data, "muteHour", R.string.home_mute_hour);
        } else if (step == HomeRules.MUTE_MORNING) {
            line = HomeSurfaces.word(this, data, "muteMorning", R.string.home_mute_until)
                    .replace("{t}", HomeSurfaces.time(this, HomeSurfaces.snoozeUntil(this), false));
        } else {
            line = HomeSurfaces.word(this, data, "muteOff", R.string.home_mute_off);
        }
        say(tile, label, line);
    }

    @Override
    public void onClick() {
        if (!HomeSurfaces.data(this).optBoolean("signedIn")) {
            open();
            return;
        }
        long now = System.currentTimeMillis();
        int step = HomeRules.nextMute(
                HomeSurfaces.snoozeStep(this), HomeSurfaces.snoozeUntil(this), now);
        HomeSurfaces.setSnooze(this, step, HomeRules.muteUntil(step, now, morning(now)));
        redraw();
    }

    /** The next 8:00 local time. */
    private static long morning(long now) {
        Calendar at = Calendar.getInstance();
        at.setTimeInMillis(now);
        at.set(Calendar.HOUR_OF_DAY, 8);
        at.set(Calendar.MINUTE, 0);
        at.set(Calendar.SECOND, 0);
        at.set(Calendar.MILLISECOND, 0);
        if (at.getTimeInMillis() <= now) {
            at.add(Calendar.DAY_OF_MONTH, 1);
        }
        return at.getTimeInMillis();
    }
}
