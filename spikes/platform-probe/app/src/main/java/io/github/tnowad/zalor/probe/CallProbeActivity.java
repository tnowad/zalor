package io.github.tnowad.zalor.probe;

import android.app.NotificationManager;
import android.content.Intent;
import android.net.Uri;
import android.os.Build;
import android.provider.Settings;

/** S7: fake calls only; nothing here can place a phone call. */
public final class CallProbeActivity extends Screen {
    @Override
    void build() {
        text("\"Ring in 8 s\": lock the phone or go home, then answer or decline. While "
                + "connected you hear beeps and the microphone level is logged.");
        button("Ring in 8 s (TelecomManager.addCall, Android 14+)", () -> ring(true));
        button("Ring in 8 s (ConnectionService)", () -> ring(false));
        button("Answer", () -> CallService.command(this, CallService.ANSWER, "app button"));
        button("Hang up / decline", () -> CallService.command(this, CallService.HANGUP,
                "app button"));
        button("Next audio route (speaker, earpiece, headset)",
                () -> CallService.command(this, CallService.ROUTE, "app button"));
        button("Full-screen intent setting", () -> {
            if (Build.VERSION.SDK_INT >= 34) {
                startActivity(new Intent(Settings.ACTION_MANAGE_APP_USE_FULL_SCREEN_INTENT,
                        Uri.parse("package:" + getPackageName())));
            } else {
                P.log(this, "S7", "no such setting before Android 14");
            }
        });
        button("Report full-screen permission", () -> P.log(this, "S7",
                Build.VERSION.SDK_INT >= 34 ? "canUseFullScreenIntent="
                        + getSystemService(NotificationManager.class).canUseFullScreenIntent()
                        : "full-screen intents need no grant before Android 14"));
    }

    private void ring(boolean addCall) {
        if (addCall && Build.VERSION.SDK_INT < 34) {
            P.log(this, "S7", "addCall needs Android 14; use the ConnectionService button");
            return;
        }
        startForegroundService(new Intent(this, CallService.class)
                .setAction(CallService.WAIT).putExtra(CallService.ADD_CALL, addCall));
    }
}
