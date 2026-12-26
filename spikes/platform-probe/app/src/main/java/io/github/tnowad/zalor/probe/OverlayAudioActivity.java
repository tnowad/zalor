package io.github.tnowad.zalor.probe;

import android.content.Intent;
import android.provider.Settings;

/** S5: the setup screen. The tests themselves are the buttons of the overlay panel. */
public final class OverlayAudioActivity extends Screen {
    @Override
    void build() {
        text("Pick a mode, then: the app closes to the home screen, WAIT 30 s, tap the overlay "
                + "buttons 1 to 6, note what you hear, reopen the app and copy the log.\n"
                + "A holder service stands for zalor's delivery service.");
        button("A: overlay WITH holder service, close app", () -> start(true));
        button("B: overlay WITHOUT any service, close app", () -> start(false));
        button("Remove overlay and holder service", () -> {
            Overlay.hide(getApplicationContext());
            stopService(new Intent(this, HolderService.class));
            P.log(this, "S5", "overlay and holder removed");
        });
    }

    private void start(boolean holder) {
        if (!Settings.canDrawOverlays(this)) {
            P.log(this, "S5", "allow display over other apps first (S6)");
            return;
        }
        Overlay.hide(getApplicationContext());
        if (holder) {
            startForegroundService(new Intent(this, HolderService.class));
        } else {
            stopService(new Intent(this, HolderService.class));
        }
        P.log(this, "S5", "mode " + (holder ? "A, holder service" : "B, no service"));
        Overlay.show(getApplicationContext());
        finishAffinity();
    }
}
