package io.github.tnowad.zalor;

import android.content.Context;
import android.content.ContextWrapper;

/**
 * What the Rust side asks about the chat views outside the main window, at any time and with no
 * main window (apps/zalor-android/src/chat_windows.rs). Rust keeps one for the life of the
 * process, so it wraps the application's context, never an activity.
 */
public final class ChatViews extends ContextWrapper {
    ChatViews(Context context) {
        super(context.getApplicationContext());
    }

    public boolean hasChatWindows() {
        return ChatWindowActivity.any(this);
    }

    /** A bubble is open or there are chat heads. */
    public boolean hasOtherChatViews() {
        return BubbleActivity.anyOpen() || ChatHeads.any();
    }

    public void closeChatWindows() {
        ChatWindowActivity.closeAll(this);
    }

    public void forgetChatWindows() {
        ChatWindowActivity.forget(this);
    }
}
