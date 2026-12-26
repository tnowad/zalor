package io.github.tnowad.zalor;

import android.content.Context;
import android.content.Intent;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.os.UserManager;
import android.util.Log;

import java.util.ArrayList;
import java.util.List;
import java.util.function.BooleanSupplier;

/**
 * Starting zalor with no activity, through {@link DeliveryService}: after Android ended the
 * process, after a reboot, or for a button pressed with nothing running. Whether it may is
 * decided in apps/zalor-android/src/gate.rs, from what the last run wrote down.
 *
 * <p>For a button that needs the client: {@link #perform}.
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

    /** How long an action waits for zalor to be connected before it counts as not done. */
    private static final long READY_MS = 30_000;
    private static final long LOOK_MS = 500;

    /** Guarded by the class, as is {@code starting}. */
    private static final List<Waiting> waiting = new ArrayList<>();
    private static boolean starting;

    /** Whether this process has its runtime, however it was started. */
    private static native boolean nativeRunning();
    /** Whether that runtime is connected to Zalo now. */
    private static native boolean nativeConnected();

    private static native boolean nativeMayStart(String files, int cause);
    private static native boolean nativeStart(HeadlessHost host, int cause);
    static native void nativeDisconnected(String files);

    private HeadlessStart() {}

    static boolean running() {
        return nativeRunning();
    }

    /**
     * For a button pressed with nothing running: starts zalor if it may, and runs {@code action}
     * once it is connected, again until it says it was done. Otherwise {@code failed}. One of the
     * two happens, on the main thread; an action that returned true is not run again. Main thread.
     */
    static void perform(Context context, BooleanSupplier action, Runnable failed) {
        Handler main = new Handler(Looper.getMainLooper());
        Waiting then = new Waiting(() -> attempt(
                main, SystemClock.elapsedRealtime() + READY_MS, action, failed), failed);
        if (nativeRunning()) {
            main.post(then.then);
        } else if (!request(context, WAKE, then)) {
            failed.run();
        }
    }

    private static void attempt(
            Handler main, long until, BooleanSupplier action, Runnable failed) {
        if (nativeConnected() && action.getAsBoolean()) {
            return;
        }
        if (SystemClock.elapsedRealtime() >= until) {
            failed.run();
        } else {
            main.postDelayed(() -> attempt(main, until, action, failed), LOOK_MS);
        }
    }

    /** Asks for the service after a reboot. */
    static void boot(Context context) {
        request(context, BOOT, null);
    }

    /** Asks for the service, which calls {@link #begin}. False: {@code then} is not kept. */
    private static boolean request(Context context, int cause, Waiting then) {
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

    /** Nothing will start: what waited for it was not done. Main thread. */
    static void refused() {
        for (Waiting one : take()) {
            one.failed.run();
        }
    }

    private static synchronized List<Waiting> take() {
        List<Waiting> all = new ArrayList<>(waiting);
        waiting.clear();
        return all;
    }

    /** Whether a start for {@code cause} would go ahead. */
    static boolean may(Context context, int cause) {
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
            starting = nativeRunning() || may(app, cause);
        }
        if (!starting) {
            refused();
            return false;
        }
        boolean running = nativeRunning();
        if (!running) {
            // The font size, dark mode and language, which the chat views follow: no activity
            // is there to say them.
            ZalorActivity.report(app.getResources().getConfiguration());
        }
        // Before the Rust side starts, which calls into it.
        Notify.attachWithoutActivity(app, running);
        Handler main = new Handler(Looper.getMainLooper());
        new Thread(() -> {
            boolean started = nativeStart(new HeadlessHost(app), cause);
            main.post(() -> {
                synchronized (HeadlessStart.class) {
                    starting = false;
                }
                Notify notify = Notify.get();
                if (!started && notify != null) {
                    notify.startFailed();
                }
                done.done(started);
                if (started) {
                    StoppedNotice.receiving(app);
                    for (Waiting one : take()) {
                        one.then.run();
                    }
                } else {
                    refused();
                }
            });
        }, "zalor-headless-start").start();
        return true;
    }

    interface Done {
        void done(boolean started);
    }

    private static final class Waiting {
        final Runnable then;
        final Runnable failed;

        Waiting(Runnable then, Runnable failed) {
            this.then = then;
            this.failed = failed;
        }
    }
}
