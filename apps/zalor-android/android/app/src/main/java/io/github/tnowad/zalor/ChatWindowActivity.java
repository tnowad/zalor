package io.github.tnowad.zalor;

import android.app.Activity;
import android.app.ActivityManager;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.net.Uri;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.widget.Toast;

import java.util.ArrayList;
import java.util.HashSet;
import java.util.List;
import java.util.Set;

/**
 * One chat in a window of its own on a large screen, beside the app or another chat: the chat
 * itself on a surface, as in a bubble. It is told the account and chat ids only. It follows the
 * screen protection and the app lock of the main window, closes on lock, sign-out, an account
 * switch and when its chat is hidden, and is not named while a passcode is set. Not exported.
 */
public final class ChatWindowActivity extends BubbleActivity {
    private static final List<ChatWindowActivity> WINDOWS = new ArrayList<>();
    /** Chats whose window was asked for and is not created yet: no task says so. */
    private static final Set<String> STARTING = new HashSet<>();
    private static final Handler MAIN = new Handler(Looper.getMainLooper());
    /** How often a window without an activity is looked for again: nothing reports its end. */
    private static final long LOOK_AGAIN = 15_000;
    /**
     * Each window holds a surface's buffers and its own textures, the emoji sheet alone 34 MB:
     * four is what fits beside the app on a tablet, and more do not fit a screen side by side.
     */
    static final int MOST = 4;
    /** A window asked for and not created within this is not coming. */
    private static final long STARTS_WITHIN = 5_000;
    private static Runnable look;

    private static native void nativeOpened();

    private static native void nativeLastClosed();

    /** Opens the chat's window, or brings it forward; false when there are too many. */
    static boolean open(Activity from, String account, String conv) {
        String key = intent(from, account, conv).getDataString();
        synchronized (WINDOWS) {
            Set<String> chats = chats(from);
            if (!chats.contains(key)) {
                if (chats.size() >= MOST) {
                    from.runOnUiThread(() -> Toast.makeText(
                            from, R.string.chat_windows_full, Toast.LENGTH_LONG).show());
                    return false;
                }
                STARTING.add(key);
                releaseUnlessStarted(from.getApplicationContext(), key);
            }
        }
        preferences(from).edit().putString("account", account).apply();
        from.runOnUiThread(() -> from.startActivity(intent(from, account, conv)));
        return true;
    }

    /** A window that never appears holds no place, and does not keep zalor running. */
    private static void releaseUnlessStarted(Context app, String key) {
        MAIN.postDelayed(() -> {
            synchronized (WINDOWS) {
                if (!STARTING.remove(key) || !WINDOWS.isEmpty()) {
                    return;
                }
            }
            if (!any(app)) {
                lastClosed();
            }
        }, STARTS_WITHIN);
    }

    /** The tasks of the chat windows, also of those whose activity Android has destroyed. */
    private static List<ActivityManager.AppTask> tasks(Context context) {
        String name = ChatWindowActivity.class.getName();
        List<ActivityManager.AppTask> windows = new ArrayList<>();
        for (ActivityManager.AppTask task
                : context.getSystemService(ActivityManager.class).getAppTasks()) {
            try {
                ComponentName of = task.getTaskInfo().baseIntent.getComponent();
                if (of != null && name.equals(of.getClassName())) {
                    windows.add(task);
                }
            } catch (IllegalArgumentException gone) {
                // Removed since the list was made.
            }
        }
        return windows;
    }

    /** The chats that have a window now: the tasks there are, and those being started. */
    private static Set<String> chats(Context context) {
        Set<String> chats = new HashSet<>();
        synchronized (WINDOWS) {
            chats.addAll(STARTING);
        }
        for (ActivityManager.AppTask task : tasks(context)) {
            try {
                chats.add(String.valueOf(task.getTaskInfo().baseIntent.getDataString()));
            } catch (IllegalArgumentException gone) {
                // Removed since the list was made.
            }
        }
        return chats;
    }

    /** Beside the app where the system can. One window per chat: the data tells them apart. */
    private static Intent intent(Context context, String account, String conv) {
        return new Intent(context, ChatWindowActivity.class)
                .setData(new Uri.Builder().scheme("zalor-window")
                        .appendPath(account).appendPath(conv).build())
                .putExtra(Notify.EXTRA_CONV, conv)
                .putExtra(Notify.EXTRA_ACCOUNT, account)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK
                        | Intent.FLAG_ACTIVITY_NEW_DOCUMENT
                        | Intent.FLAG_ACTIVITY_LAUNCH_ADJACENT);
    }

    private static SharedPreferences preferences(Context context) {
        return context.getSharedPreferences("chat_windows", Context.MODE_PRIVATE);
    }

    static boolean any(Context context) {
        return !chats(context).isEmpty();
    }

    /** Takes every window's task away, from any thread. */
    static void closeAll(Context context) {
        synchronized (WINDOWS) {
            STARTING.clear();
        }
        MAIN.removeCallbacksAndMessages(null);
        for (ActivityManager.AppTask task : tasks(context)) {
            task.finishAndRemoveTask();
        }
    }

    static void forget(Context context) {
        preferences(context).edit().remove("account").apply();
    }

    /** The screen protection or the passcode changed. */
    static void protectAll() {
        synchronized (WINDOWS) {
            for (ChatWindowActivity window : WINDOWS) {
                window.runOnUiThread(window::protect);
            }
        }
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        // Before anything of the chat can be drawn.
        protect();
        synchronized (WINDOWS) {
            WINDOWS.add(this);
            STARTING.remove(getIntent().getDataString());
        }
        try {
            System.loadLibrary("zalor_android");
            nativeOpened();
        } catch (UnsatisfiedLinkError e) {
            // Nothing of zalor runs here: nothing to tell.
        }
        super.onCreate(savedInstanceState);
    }

    /** The surface decides: the chat, the account, the lock. */
    @Override
    boolean admit() {
        return true;
    }

    @Override
    boolean window() {
        return true;
    }

    /**
     * No plain view: the app is started on the chat instead. Not while a passcode is set, nor
     * for a hidden chat or an account other than the one windows were last opened for.
     */
    @Override
    void noChat() {
        String conv = getIntent().getStringExtra(Notify.EXTRA_CONV);
        String account = getIntent().getStringExtra(Notify.EXTRA_ACCOUNT);
        try {
            if (!Guard.locks(this)
                    && account.equals(preferences(this).getString("account", null))
                    && !ZalorSurfaceView.refused(account, conv)) {
                ZalorSurfaceView.openInApp(account, conv);
                startActivity(new Intent(this, ZalorActivity.class).addFlags(
                        Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_SINGLE_TOP));
            }
        } catch (UnsatisfiedLinkError e) {
            // Nothing of zalor runs here; the window just closes.
        }
        gone();
    }

    @Override
    void gone() {
        finishAndRemoveTask();
    }

    @Override
    void titled(String name) {
        label(Guard.locks(this) || name.isEmpty() ? "zalor" : name);
    }

    @SuppressWarnings("deprecation")
    private void label(String name) {
        setTitle(name);
        setTaskDescription(new ActivityManager.TaskDescription(name));
    }

    private void protect() {
        Guard.protect(this);
        if (Guard.locks(this)) {
            label("zalor");
        }
    }

    @Override
    protected void onResume() {
        super.onResume();
        protect();
    }

    @Override
    protected void onDestroy() {
        boolean none;
        synchronized (WINDOWS) {
            WINDOWS.remove(this);
            none = WINDOWS.isEmpty();
        }
        super.onDestroy();
        if (!none) {
            return;
        }
        Context app = getApplicationContext();
        Set<String> left = chats(app);
        if (isFinishing()) {
            // Its own task may still be listed.
            left.remove(getIntent().getDataString());
        }
        if (left.isEmpty()) {
            lastClosed();
        } else {
            lookAgain(app);
        }
    }

    /**
     * Android destroyed a window's activity and kept its task: swiping that away from the
     * recent apps reports nothing, so the tasks are looked at until a window is back or none is.
     */
    private static void lookAgain(Context app) {
        MAIN.removeCallbacks(look);
        look = () -> {
            synchronized (WINDOWS) {
                if (!WINDOWS.isEmpty()) {
                    return;
                }
            }
            if (any(app)) {
                lookAgain(app);
            } else {
                lastClosed();
            }
        };
        MAIN.postDelayed(look, LOOK_AGAIN);
    }

    private static void lastClosed() {
        System.loadLibrary("zalor_android");
        nativeLastClosed();
    }
}
