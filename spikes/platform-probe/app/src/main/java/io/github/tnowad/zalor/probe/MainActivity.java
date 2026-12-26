package io.github.tnowad.zalor.probe;

import android.Manifest;
import android.content.Intent;
import android.os.Build;

public final class MainActivity extends Screen {
    @Override
    void build() {
        text("Throwaway platform checks. No account, no network. See SPIKE.md.");
        button("Grant microphone and notifications", () -> {
            if (Build.VERSION.SDK_INT >= 33) {
                requestPermissions(new String[] {Manifest.permission.RECORD_AUDIO,
                        Manifest.permission.POST_NOTIFICATIONS}, 1);
            } else {
                requestPermissions(new String[] {Manifest.permission.RECORD_AUDIO}, 1);
            }
        });
        button("S6: overlay permission (do this first)", () -> open(PermissionActivity.class));
        button("S5: audio from an overlay", () -> open(OverlayAudioActivity.class));
        button("S7: calls through Telecom", () -> open(CallProbeActivity.class));
        button("S8: message notification and car reply", () -> open(MessageProbeActivity.class));
    }

    private void open(Class<?> screen) {
        startActivity(new Intent(this, screen));
    }

    @Override
    public void onRequestPermissionsResult(int code, String[] names, int[] results) {
        for (int i = 0; i < names.length; i++) {
            P.log(this, "--", names[i] + (results[i] == 0 ? " granted" : " REFUSED"));
        }
    }
}
