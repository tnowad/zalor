package io.github.tnowad.zalor;

import android.app.ActivityManager;
import android.app.Application;
import android.app.ApplicationExitInfo;
import android.os.Build;

import java.util.List;

/** Spike S3: journals each process start and how the one before it ended (ANR, crash, killed). */
public final class SpikeApp extends Application {
    @Override
    public void onCreate() {
        super.onCreate();
        SpikeLog.add(this, "PROCESS START (" + Build.MANUFACTURER + " " + Build.MODEL
                + ", Android API " + Build.VERSION.SDK_INT + ")");
        if (Build.VERSION.SDK_INT >= 30) {
            List<ApplicationExitInfo> exits = getSystemService(ActivityManager.class)
                    .getHistoricalProcessExitReasons(null, 0, 1);
            if (!exits.isEmpty()) {
                ApplicationExitInfo exit = exits.get(0);
                SpikeLog.add(this, "previous process " + exit.getPid() + " ended: "
                        + reason(exit.getReason()) + " (" + exit.getDescription() + ") at "
                        + exit.getTimestamp());
            }
        }
        Thread.UncaughtExceptionHandler before = Thread.getDefaultUncaughtExceptionHandler();
        Thread.setDefaultUncaughtExceptionHandler((thread, error) -> {
            SpikeLog.add(this, "JAVA CRASH " + error.getClass().getName());
            if (before != null) {
                before.uncaughtException(thread, error);
            }
        });
    }

    private static String reason(int reason) {
        switch (reason) {
            case 1: return "EXIT_SELF";
            case 2: return "SIGNALED";
            case 3: return "LOW_MEMORY";
            case 4: return "CRASH";
            case 5: return "CRASH_NATIVE";
            case 6: return "ANR";
            case 9: return "EXCESSIVE_RESOURCE_USAGE";
            case 10: return "USER_REQUESTED";
            case 11: return "USER_STOPPED";
            case 13: return "OTHER";
            case 14: return "FREEZER";
            default: return "reason " + reason;
        }
    }
}
