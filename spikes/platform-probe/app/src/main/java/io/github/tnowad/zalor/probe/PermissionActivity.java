package io.github.tnowad.zalor.probe;

import android.app.AppOpsManager;
import android.content.Intent;
import android.content.pm.InstallSourceInfo;
import android.content.pm.PackageManager;
import android.net.Uri;
import android.os.Build;
import android.os.Process;
import android.provider.Settings;

/** S6: can a normal user allow "display over other apps" for a sideloaded APK? */
public final class PermissionActivity extends Screen {
    private Boolean last;

    @Override
    void build() {
        text("For a valid result install by opening the APK file on the phone (Files app), "
                + "not with adb install: adb installs are not restricted.");
        text("Instruction under test:\n"
                + "1. Turn on \"Allow display over other apps\" for zalor platform probe. If "
                + "Android says it is a restricted setting, tap OK.\n"
                + "2. Then open Settings > Apps > zalor platform probe > the three dots > Allow "
                + "restricted settings, and turn the switch on again.");
        button("Open the overlay permission screen", () -> open(
                Settings.ACTION_MANAGE_OVERLAY_PERMISSION));
        button("Open this app's info page (three dots)", () -> open(
                Settings.ACTION_APPLICATION_DETAILS_SETTINGS));
        button("Show a test bubble", () -> {
            if (Settings.canDrawOverlays(this)) {
                Overlay.show(getApplicationContext());
            } else {
                P.log(this, "S6", "cannot: permission is off");
            }
        });
        button("Report now", this::report);
    }

    private void open(String action) {
        P.log(this, "S6", "opening " + action);
        startActivity(new Intent(action, Uri.parse("package:" + getPackageName())));
    }

    private void report() {
        StringBuilder out = new StringBuilder("canDrawOverlays=" + Settings.canDrawOverlays(this));
        if (Build.VERSION.SDK_INT >= 30) {
            try {
                InstallSourceInfo source =
                        getPackageManager().getInstallSourceInfo(getPackageName());
                out.append(", installer=").append(source.getInstallingPackageName());
                if (Build.VERSION.SDK_INT >= 33) {
                    // 1 other, 2 store, 3 local file, 4 downloaded file.
                    out.append(", packageSource=").append(source.getPackageSource());
                }
            } catch (PackageManager.NameNotFoundException e) {
                out.append(", install source unknown");
            }
        }
        if (Build.VERSION.SDK_INT >= 33) {
            // Not a public op: informational only, some builds refuse the question.
            try {
                int mode = getSystemService(AppOpsManager.class).unsafeCheckOpNoThrow(
                        "android:access_restricted_settings", Process.myUid(), getPackageName());
                out.append(", restricted-settings op mode=").append(mode);
            } catch (RuntimeException e) {
                out.append(", restricted-settings op unreadable");
            }
        }
        P.log(this, "S6", out.toString());
    }

    @Override
    protected void onResume() {
        super.onResume();
        boolean now = Settings.canDrawOverlays(this);
        if (last == null || last != now) {
            last = now;
            report();
        }
    }
}
