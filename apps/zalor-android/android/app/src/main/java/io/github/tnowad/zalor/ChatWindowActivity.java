package io.github.tnowad.zalor;

import android.app.Activity;
import android.app.ActivityManager;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.net.Uri;
import android.os.Bundle;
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
    /** The chats this process has a window for, also one Android destroyed and will remake. */
    private static final Set<String> OPENED = new HashSet<>();
    /**
     * Each window holds a surface's buffers and its own textures, the emoji sheet alone 34 MB:
     * four is what fits beside the app on a tablet, and more do not fit a screen side by side.
     */
    static final int MOST = 4;

    /** Android brought this window back in a process that had not opened it. */
    private boolean restored;

    private static native void nativeLastClosed();

    /** Opens the chat's window, or brings it forward; false when there are too many. */
    static boolean open(Activity from, String account, String conv) {
        String key = key(account, conv);
        synchronized (WINDOWS) {
            if (!OPENED.contains(key) && OPENED.size() >= MOST) {
                from.runOnUiThread(() -> Toast.makeText(
                        from, R.string.chat_windows_full, Toast.LENGTH_LONG).show());
                return false;
            }
            OPENED.add(key);
        }
        preferences(from).edit().putString("account", account).apply();
        from.runOnUiThread(() -> from.startActivity(intent(from, account, conv)));
        return true;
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

    private static String key(String account, String conv) {
        return account + "/" + conv;
    }

    private static SharedPreferences preferences(Context context) {
        return context.getSharedPreferences("chat_windows", Context.MODE_PRIVATE);
    }

    static boolean any() {
        synchronized (WINDOWS) {
            return !OPENED.isEmpty();
        }
    }

    /** Takes every window's task away, from any thread. */
    static void closeAll(Context context) {
        String name = ChatWindowActivity.class.getName();
        for (ActivityManager.AppTask task
                : context.getSystemService(ActivityManager.class).getAppTasks()) {
            ComponentName of = task.getTaskInfo().baseIntent.getComponent();
            if (of != null && name.equals(of.getClassName())) {
                task.finishAndRemoveTask();
            }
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
        String key = windowKey();
        synchronized (WINDOWS) {
            WINDOWS.add(this);
            restored = key != null && OPENED.add(key);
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

    private String windowKey() {
        String conv = getIntent().getStringExtra(Notify.EXTRA_CONV);
        String account = getIntent().getStringExtra(Notify.EXTRA_ACCOUNT);
        return conv == null || account == null ? null : key(account, conv);
    }

    /**
     * No plain view, and the app is not started by a window that may not show. One brought back
     * after its process died has the app open its chat, which the app does for that account
     * only and never for a hidden chat.
     */
    @Override
    void noChat() {
        String conv = getIntent().getStringExtra(Notify.EXTRA_CONV);
        String account = getIntent().getStringExtra(Notify.EXTRA_ACCOUNT);
        if (restored && account.equals(preferences(this).getString("account", null))) {
            ZalorSurfaceView.openInApp(account, conv);
            startActivity(new Intent(this, ZalorActivity.class).addFlags(
                    Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_SINGLE_TOP));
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
        boolean last = false;
        synchronized (WINDOWS) {
            WINDOWS.remove(this);
            // Not one Android destroyed to remake later: its chat still has its window.
            if (isFinishing() && windowKey() != null) {
                last = OPENED.remove(windowKey()) && OPENED.isEmpty();
            }
        }
        super.onDestroy();
        if (last) {
            System.loadLibrary("zalor_android");
            nativeLastClosed();
        }
    }
}
