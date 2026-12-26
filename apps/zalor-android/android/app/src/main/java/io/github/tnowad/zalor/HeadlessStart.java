package io.github.tnowad.zalor;

import android.content.Context;
import android.content.Intent;
import android.os.Handler;
import android.os.Looper;
import android.os.UserManager;
import android.util.Log;

import java.util.ArrayList;
import java.util.List;

/**
 * Starting zalor with no activity, through {@link DeliveryService}: after Android ended the
 * process, after a reboot, or for a button pressed with nothing running. Whether it may is
 * decided in apps/zalor-android/src/gate.rs, from what the last run wrote down.
 *
 * <p>For notification actions, tiles and widgets: call {@link #wake} and do the work in
 * {@code then}.
 */
final class HeadlessStart {
    static final String EXTRA_CAUSE = "io.github.tnowad.zalor.cause";
    static final int NONE = 0;
    static final int RESTART = 1;
    static final int BOOT = 2;
    static final int WAKE = 3;

    static {
        System.loadLibrary("zalor_android");
    }

    /** Guarded by the class, as is {@code starting}. */
    private static final List<Runnable> waiting = new ArrayList<>();
    private static boolean starting;

    /** Whether this process has its runtime, however it was started. */
    private static native boolean nativeRunning();

    private static native boolean nativeMayStart(String files, int cause);
    private static native boolean nativeStart(HeadlessHost host, int cause);
    static native void nativeDisconnected(String files);

    private HeadlessStart() {}

    /**
     * Runs {@code then} on the main thread once zalor runs, starting it if it may. False, and
     * {@code then} never runs, if it may not: zalor was disconnected, quit, signed out or taken
     * over, background delivery is off, or the phone has not been unlocked yet. True is not a
     * promise: a start that then fails drops {@code then}.
     */
    static boolean wake(Context context, Runnable then) {
        if (nativeRunning()) {
            new Handler(Looper.getMainLooper()).post(then);
            return true;
        }
        return request(context, WAKE, then);
    }

    /** Asks for the service, which calls {@link #begin}. */
    static boolean request(Context context, int cause, Runnable then) {
        if (!may(context, cause)) {
            return false;
        }
        synchronized (HeadlessStart.class) {
            if (then != null) {
                waiting.add(then);
            }
        }
        try {
            context.startForegroundService(new Intent(context, DeliveryService.class)
                    .putExtra(EXTRA_CAUSE, cause));
            return true;
        } catch (RuntimeException e) {
            // Android 12 and later: no start from the background without an exemption.
            Log.w("zalor", "cannot start in the background: " + e.getClass().getSimpleName());
            synchronized (HeadlessStart.class) {
                waiting.remove(then);
            }
            return false;
        }
    }

    private static boolean may(Context context, int cause) {
        // Before the first unlock neither the files nor their key can be read: wait for the
        // unlock, when BOOT_COMPLETED comes.
        return context.getSystemService(UserManager.class).isUserUnlocked()
                && nativeMayStart(context.getFilesDir().getAbsolutePath(), cause);
    }

    /**
     * From the service, already in the foreground; main thread. {@code done} hears whether zalor
     * runs, later. False: nothing starts, and the service must stop.
     */
    static boolean begin(Context context, int cause, Done done) {
        Context app = context.getApplicationContext();
        synchronized (HeadlessStart.class) {
            if (starting) {
                return true;
            }
            // Already running: nothing is started, and nothing refused.
            if (!nativeRunning() && !may(app, cause)) {
                waiting.clear();
                return false;
            }
            starting = true;
        }
        // Before the Rust side starts, which calls into it.
        Notify.attachWithoutActivity(app);
        Handler main = new Handler(Looper.getMainLooper());
        new Thread(() -> {
            boolean started = nativeStart(new HeadlessHost(app), cause);
            main.post(() -> {
                List<Runnable> then;
                synchronized (HeadlessStart.class) {
                    starting = false;
                    then = new ArrayList<>(waiting);
                    waiting.clear();
                }
                done.done(started);
                if (started) {
                    for (Runnable action : then) {
                        action.run();
                    }
                }
            });
        }, "zalor-headless-start").start();
        return true;
    }

    interface Done {
        void done(boolean started);
    }
}
