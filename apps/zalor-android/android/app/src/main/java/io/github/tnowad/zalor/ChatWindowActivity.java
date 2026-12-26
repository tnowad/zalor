package io.github.tnowad.zalor;

import android.app.ActivityManager;
import android.content.Context;
import android.content.Intent;
import android.net.Uri;
import android.os.Bundle;

import java.util.ArrayList;
import java.util.List;

/**
 * One chat in a window of its own on a large screen, beside the app or another chat: the chat
 * itself on a surface, as in a bubble. It is told the account and chat ids only. It follows the
 * screen protection and the app lock of the main window, closes on lock, sign-out, an account
 * switch and when its chat is hidden, and is not named while a passcode is set. Not exported.
 */
public final class ChatWindowActivity extends BubbleActivity {
    private static final List<ChatWindowActivity> WINDOWS = new ArrayList<>();

    /** Opens the chat's window, or brings it forward, beside this one where the system can. */
    static void open(Context context, String account, String conv) {
        context.startActivity(new Intent(context, ChatWindowActivity.class)
                // One window per chat: the data tells them apart.
                .setData(new Uri.Builder().scheme("zalor-window")
                        .appendPath(account).appendPath(conv).build())
                .putExtra(Notify.EXTRA_CONV, conv)
                .putExtra(Notify.EXTRA_ACCOUNT, account)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK
                        | Intent.FLAG_ACTIVITY_NEW_DOCUMENT
                        | Intent.FLAG_ACTIVITY_LAUNCH_ADJACENT));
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

    /** No plain view: the app has the chat. */
    @Override
    void noChat() {
        startActivity(new Intent(this, ZalorActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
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
        synchronized (WINDOWS) {
            WINDOWS.remove(this);
        }
        super.onDestroy();
    }
}
