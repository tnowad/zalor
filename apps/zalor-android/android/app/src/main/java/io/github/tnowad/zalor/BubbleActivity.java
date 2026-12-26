package io.github.tnowad.zalor;

import android.annotation.SuppressLint;
import android.app.Activity;
import android.content.Intent;
import android.os.Build;
import android.os.Bundle;
import android.util.Log;
import android.text.InputType;
import android.view.Gravity;
import android.view.ViewGroup;
import android.view.inputmethod.EditorInfo;
import android.widget.EditText;
import android.widget.ImageButton;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import android.window.OnBackInvokedCallback;
import android.window.OnBackInvokedDispatcher;

import java.util.ArrayList;
import java.util.Iterator;
import java.util.List;

/**
 * A chat's bubble. It draws the chat itself (ZalorSurfaceView); where that cannot be done, or
 * the settings say so, it is a small native view with the lines of the notification and a reply
 * field. It opens only for chats whose text the notification may show, and never while an app
 * lock is set. Not exported.
 */
public class BubbleActivity extends Activity {
    private static final List<BubbleActivity> OPEN = new ArrayList<>();

    private static final String TAG = "zalor-bubble";
    /** A chat not drawn by then is taken to be one that cannot be. */
    private static final long DRAWN_WITHIN = 6000;

    /**
     * {@code front}: the pickers in use are this bubble's. Else they go back to the window, if
     * they were still this bubble's.
     */
    private static native void nativeFront(FileActions files, boolean front);

    private String conv;
    private String account;
    private FileActions files;
    private ZalorSurfaceView chat;
    /** An OnBackInvokedCallback, which older Android has no class for. */
    private Object backCallback;
    private Runnable giveUp;
    private boolean drawn;
    private TextView text;
    private ScrollView scroll;
    /** The user's own replies, which the notification does not hold. */
    private final StringBuilder sent = new StringBuilder();

    /** Whether any chat has a bubble open. */
    static boolean anyOpen() {
        synchronized (OPEN) {
            return !OPEN.isEmpty();
        }
    }

    static boolean isOpen(String conv) {
        synchronized (OPEN) {
            for (BubbleActivity bubble : OPEN) {
                if (bubble.conv.equals(conv)) {
                    return true;
                }
            }
        }
        return false;
    }

    static void changed(String conv) {
        synchronized (OPEN) {
            for (BubbleActivity bubble : OPEN) {
                if (bubble.conv.equals(conv)) {
                    bubble.runOnUiThread(bubble::refresh);
                }
            }
        }
    }

    static void closeAll() {
        close(null);
    }

    /** Closes the chat's bubble, or with null every one; it counts as closed at once. */
    static void close(String conv) {
        synchronized (OPEN) {
            for (Iterator<BubbleActivity> bubbles = OPEN.iterator(); bubbles.hasNext(); ) {
                BubbleActivity bubble = bubbles.next();
                if (conv == null || bubble.conv.equals(conv)) {
                    bubbles.remove();
                    bubble.runOnUiThread(bubble::finish);
                }
            }
        }
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        conv = getIntent().getStringExtra(Notify.EXTRA_CONV);
        account = getIntent().getStringExtra(Notify.EXTRA_ACCOUNT);
        if (conv == null || account == null || !admit()) {
            gone();
            return;
        }
        if (!chat()) {
            noChat();
        }
    }

    /** Whether this may be shown, and by this activity; counts it as open. */
    boolean admit() {
        Notify notify = Notify.get();
        if (Guard.locks(this)) {
            return false;
        }
        if (notify == null || notify.shown(conv) == null) {
            // The process that knew the chat is gone: the app opens it.
            // Not by the chat's id alone: the same one may be another account's by now.
            ZalorSurfaceView.openInApp(account, conv);
            startActivity(new Intent(this, ZalorActivity.class).addFlags(
                    Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_SINGLE_TOP));
            return false;
        }
        if (!mine(notify.shown(conv))) {
            return false;
        }
        setTitle(notify.shown(conv).title);
        synchronized (OPEN) {
            OPEN.add(this);
        }
        return true;
    }

    /** A chat window rather than a bubble. */
    boolean window() {
        return false;
    }

    /** The chat cannot be drawn: a bubble shows the newest lines instead. */
    void noChat() {
        plain();
    }

    /** What the chat is called now; a bubble is named by its notification. */
    void titled(String name) {
    }

    /** The chat may not be shown, or not any more. */
    void gone() {
        finish();
    }

    /** A notification of this chat, of the account the bubble was made for. */
    private boolean mine(Notify.Shown shown) {
        return shown != null && shown.account.equals(account);
    }

    /** The chat itself; false when the plain view is to be shown instead. */
    private boolean chat() {
        try {
            if (!window() && ZalorSurfaceView.simpleBubbleChosen()) {
                return false;
            }
            ZalorSurfaceView view = new ZalorSurfaceView(
                    this, account, conv, window(), new ZalorSurfaceView.Listener() {
                @Override
                public void shown() {
                    Log.i(TAG, "the chat is drawn");
                    drawn = true;
                    getWindow().getDecorView().removeCallbacks(giveUp);
                }

                @Override
                public void backChanged(boolean can) {
                    takeBack(can);
                }

                @Override
                public void closed() {
                    gone();
                }

                @Override
                public void titled(String name) {
                    BubbleActivity.this.titled(name);
                }

                @Override
                public void failed() {
                    Log.w(TAG, "the chat cannot be drawn");
                    fallBack();
                }
            });
            if (!view.opened()) {
                return false;
            }
            files = new FileActions(this);
            chat = view;
            chat.setFitsSystemWindows(true);
            setContentView(chat);
            giveUp = () -> {
                Log.w(TAG, "the chat was not drawn in time");
                fallBack();
            };
            return true;
        } catch (RuntimeException | UnsatisfiedLinkError e) {
            Log.w(TAG, "no chat surface: " + e.getClass().getSimpleName());
            return false;
        }
    }

    /** Back goes to the chat while something is open in it; otherwise it is the system's. */
    private void takeBack(boolean take) {
        if (Build.VERSION.SDK_INT < 33) {
            return;
        }
        if (backCallback == null) {
            backCallback = (OnBackInvokedCallback) () -> {
                if (chat != null) {
                    chat.back();
                }
            };
        }
        OnBackInvokedDispatcher dispatcher = getOnBackInvokedDispatcher();
        OnBackInvokedCallback callback = (OnBackInvokedCallback) backCallback;
        dispatcher.unregisterOnBackInvokedCallback(callback);
        if (take) {
            dispatcher.registerOnBackInvokedCallback(
                    OnBackInvokedDispatcher.PRIORITY_DEFAULT, callback);
        }
    }

    /** For Android before 13; later ones call {@link #takeBack}'s callback. */
    @Override
    @SuppressWarnings("deprecation")
    @SuppressLint("GestureBackNavigation")
    public void onBackPressed() {
        if (chat == null || !chat.back()) {
            super.onBackPressed();
        }
    }

    private void fallBack() {
        if (chat == null || isFinishing() || isDestroyed()) {
            return;
        }
        dropChat();
        noChat();
    }

    private void dropChat() {
        if (chat == null) {
            return;
        }
        getWindow().getDecorView().removeCallbacks(giveUp);
        nativeFront(files, false);
        takeBack(false);
        chat.release();
        chat = null;
        files.release();
    }

    @Override
    protected void onResume() {
        super.onResume();
        if (chat != null) {
            // The time runs only while the bubble is on screen, where a surface is made.
            getWindow().getDecorView().removeCallbacks(giveUp);
            if (!drawn) {
                getWindow().getDecorView().postDelayed(giveUp, DRAWN_WITHIN);
            }
            front(hasWindowFocus());
            MediaBridge.inFront(this);
        }
    }

    @Override
    protected void onPause() {
        MediaBridge.gone(this);
        if (chat != null) {
            getWindow().getDecorView().removeCallbacks(giveUp);
            front(false);
        }
        super.onPause();
    }

    @Override
    public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);
        front(hasFocus);
    }

    private void front(boolean focused) {
        if (chat != null) {
            nativeFront(files, focused);
            chat.front(focused);
        }
    }

    @Override
    public void onTrimMemory(int level) {
        super.onTrimMemory(level);
        if (chat != null && level >= TRIM_MEMORY_RUNNING_LOW) {
            chat.trim();
        }
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (files != null) {
            files.onResult(requestCode, resultCode, data);
        }
    }

    /** The lines of the notification and a reply field. */
    private void plain() {
        Notify notify = Notify.get();
        if (notify == null) {
            finish();
            return;
        }
        int pad = Math.round(12 * getResources().getDisplayMetrics().density);
        int target = Math.round(48 * getResources().getDisplayMetrics().density);
        LinearLayout page = new LinearLayout(this);
        page.setOrientation(LinearLayout.VERTICAL);
        page.setPadding(pad, pad, pad, pad);
        page.setFitsSystemWindows(true);
        text = new TextView(this);
        text.setTextSize(16);
        scroll = new ScrollView(this);
        scroll.addView(text);
        page.addView(scroll, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, 0, 1));
        LinearLayout row = new LinearLayout(this);
        row.setGravity(Gravity.CENTER_VERTICAL);
        EditText field = new EditText(this);
        field.setHint(notify.replyLabel());
        field.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_CAP_SENTENCES);
        field.setImeOptions(EditorInfo.IME_ACTION_SEND);
        field.setMinHeight(target);
        ImageButton send = new ImageButton(this);
        send.setImageResource(android.R.drawable.ic_menu_send);
        send.setContentDescription(notify.replyLabel());
        send.setMinimumWidth(target);
        send.setMinimumHeight(target);
        send.setOnClickListener(v -> send(field));
        field.setOnEditorActionListener((v, action, event) -> {
            send(field);
            return true;
        });
        row.addView(field, new LinearLayout.LayoutParams(
                0, ViewGroup.LayoutParams.WRAP_CONTENT, 1));
        row.addView(send);
        page.addView(row);
        setContentView(page);
        refresh();
    }

    private void send(EditText field) {
        String words = field.getText().toString().trim();
        Notify notify = Notify.get();
        if (words.isEmpty() || notify == null) {
            return;
        }
        if (Notify.nativeReply(conv, words)) {
            sent.append('\n').append(notify.you()).append(": ").append(words);
            field.setText("");
        } else {
            sent.append('\n').append(notify.failedText());
        }
        refresh();
    }

    private void refresh() {
        Notify notify = Notify.get();
        Notify.Shown shown = notify == null ? null : notify.shown(conv);
        // Null while the chat itself is drawn.
        if (!mine(shown) || text == null) {
            return;
        }
        StringBuilder all = new StringBuilder();
        for (int i = 0; i < shown.texts.length; i++) {
            all.append(shown.senders[i]).append(": ").append(shown.texts[i]).append('\n');
        }
        text.setText(all.append(sent));
        scroll.post(() -> scroll.fullScroll(ScrollView.FOCUS_DOWN));
    }

    @Override
    protected void onDestroy() {
        boolean none;
        synchronized (OPEN) {
            OPEN.remove(this);
            none = OPEN.isEmpty();
        }
        dropChat();
        super.onDestroy();
        // Not one Android destroyed to make again.
        if (none && !window() && isFinishing()) {
            viewClosed();
        }
    }

    private static native void nativeViewClosed();

    /** A bubble or the last chat head is gone: zalor may have been running for it. */
    static void viewClosed() {
        try {
            System.loadLibrary("zalor_android");
            nativeViewClosed();
        } catch (UnsatisfiedLinkError e) {
            // Nothing of zalor runs here.
        }
    }
}
