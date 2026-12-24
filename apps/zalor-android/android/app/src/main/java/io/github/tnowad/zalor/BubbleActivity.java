package io.github.tnowad.zalor;

import android.app.Activity;
import android.os.Bundle;
import android.text.InputType;
import android.view.Gravity;
import android.view.ViewGroup;
import android.view.inputmethod.EditorInfo;
import android.widget.EditText;
import android.widget.ImageButton;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import java.util.ArrayList;
import java.util.Iterator;
import java.util.List;

/**
 * A chat's bubble: the lines of its notification and a reply field. The app's own screens draw
 * into one window only, so this is a small native view; it opens only for chats whose text the
 * notification may show, and never while an app lock is set. Not exported.
 */
public final class BubbleActivity extends Activity {
    private static final List<BubbleActivity> OPEN = new ArrayList<>();

    private String conv;
    private TextView text;
    private ScrollView scroll;
    /** The user's own replies, which the notification does not hold. */
    private final StringBuilder sent = new StringBuilder();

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
        Notify notify = Notify.get();
        if (conv == null || notify == null || notify.shown(conv) == null || Guard.locks(this)) {
            finish();
            return;
        }
        setTitle(notify.shown(conv).title);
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
        synchronized (OPEN) {
            OPEN.add(this);
        }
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
        if (shown == null) {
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
        synchronized (OPEN) {
            OPEN.remove(this);
        }
        super.onDestroy();
    }
}
