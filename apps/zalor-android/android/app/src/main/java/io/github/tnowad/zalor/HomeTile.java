package io.github.tnowad.zalor;

import android.annotation.SuppressLint;
import android.app.PendingIntent;
import android.content.Intent;
import android.os.Build;
import android.service.quicksettings.Tile;
import android.service.quicksettings.TileService;

/** What the two Quick Settings tiles share. */
abstract class HomeTile extends TileService {
    abstract void draw(Tile tile);

    @Override
    public void onStartListening() {
        redraw();
    }

    void redraw() {
        Tile tile = getQsTile();
        if (tile != null) {
            draw(tile);
            tile.updateTile();
        }
    }

    static void say(Tile tile, String label, String line) {
        if (Build.VERSION.SDK_INT >= 29) {
            tile.setLabel(label);
            tile.setSubtitle(line);
        } else {
            tile.setLabel(label + ": " + line);
        }
        tile.setContentDescription(label + ", " + line);
    }

    /** Opens the app, after the phone is unlocked. */
    @SuppressLint("StartActivityAndCollapseDeprecated")
    @SuppressWarnings("deprecation")
    void open() {
        Intent app = new Intent(this, ZalorActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        Runnable start = () -> {
            if (Build.VERSION.SDK_INT >= 34) {
                startActivityAndCollapse(PendingIntent.getActivity(this, 0, app,
                        PendingIntent.FLAG_IMMUTABLE));
            } else {
                startActivityAndCollapse(app);
            }
        };
        if (isLocked()) {
            unlockAndRun(start);
        } else {
            start.run();
        }
    }
}
