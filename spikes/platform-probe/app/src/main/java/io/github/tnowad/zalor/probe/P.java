package io.github.tnowad.zalor.probe;

import android.app.ActivityManager;
import android.app.KeyguardManager;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.content.Context;
import android.media.AudioAttributes;
import android.media.RingtoneManager;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.util.Log;

import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.StandardOpenOption;
import java.text.SimpleDateFormat;
import java.util.Date;
import java.util.Locale;
import java.util.concurrent.CopyOnWriteArrayList;

/** The log every probe writes to (screen, file, logcat tag zprobe), and small shared things. */
final class P {
    static final String CH_QUIET = "quiet";
    static final String CH_CALL = "calls";
    static final String CH_MESSAGE = "messages";
    static final Handler MAIN = new Handler(Looper.getMainLooper());
    static final CopyOnWriteArrayList<Runnable> LISTENERS = new CopyOnWriteArrayList<>();

    /** Activities of ours that are started, and when the last one stopped. */
    static int visible;
    static long hiddenAt;

    private P() {}

    private static Path file(Context c) {
        return c.getApplicationContext().getFilesDir().toPath().resolve("probe.log");
    }

    static synchronized void log(Context c, String spike, String text) {
        String time = new SimpleDateFormat("HH:mm:ss.SSS", Locale.US).format(new Date());
        String line = time + " " + spike + " " + text + "\n";
        Log.i("zprobe", spike + " " + text);
        try {
            Files.write(file(c), line.getBytes(StandardCharsets.UTF_8),
                    StandardOpenOption.CREATE, StandardOpenOption.APPEND);
        } catch (IOException e) {
            Log.w("zprobe", "cannot write the log", e);
        }
        MAIN.post(() -> LISTENERS.forEach(Runnable::run));
    }

    static synchronized String read(Context c) {
        String head = Build.MANUFACTURER + " " + Build.MODEL + ", Android " + Build.VERSION.RELEASE
                + " (API " + Build.VERSION.SDK_INT + "), patch " + Build.VERSION.SECURITY_PATCH
                + ", probe target 36\n";
        try {
            return head + new String(Files.readAllBytes(file(c)), StandardCharsets.UTF_8);
        } catch (IOException e) {
            return head;
        }
    }

    static synchronized void clear(Context c) {
        try {
            Files.deleteIfExists(file(c));
        } catch (IOException e) {
            Log.w("zprobe", "cannot clear the log", e);
        }
        MAIN.post(() -> LISTENERS.forEach(Runnable::run));
    }

    /** What the system thinks of the process right now: it decides what a tap may do. */
    static String state(Context c) {
        ActivityManager.RunningAppProcessInfo info = new ActivityManager.RunningAppProcessInfo();
        ActivityManager.getMyMemoryState(info);
        boolean locked = c.getSystemService(KeyguardManager.class).isKeyguardLocked();
        String hidden = visible > 0 ? "an activity is visible"
                : hiddenAt == 0 ? "no activity since process start"
                : "no activity for " + (SystemClock.elapsedRealtime() - hiddenAt) / 1000 + " s";
        return "[" + hidden + ", importance " + info.importance + (locked ? ", locked" : "") + "]";
    }

    static void channels(Context c) {
        NotificationManager m = c.getSystemService(NotificationManager.class);
        m.createNotificationChannel(new NotificationChannel(
                CH_QUIET, "Services", NotificationManager.IMPORTANCE_LOW));
        NotificationChannel calls = new NotificationChannel(
                CH_CALL, "Test calls", NotificationManager.IMPORTANCE_HIGH);
        calls.setSound(RingtoneManager.getDefaultUri(RingtoneManager.TYPE_RINGTONE),
                new AudioAttributes.Builder()
                        .setUsage(AudioAttributes.USAGE_NOTIFICATION_RINGTONE)
                        .build());
        calls.enableVibration(true);
        m.createNotificationChannel(calls);
        m.createNotificationChannel(new NotificationChannel(
                CH_MESSAGE, "Test messages", NotificationManager.IMPORTANCE_HIGH));
    }
}
