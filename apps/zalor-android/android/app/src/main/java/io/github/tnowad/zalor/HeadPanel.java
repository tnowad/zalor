package io.github.tnowad.zalor;

import android.content.Context;
import android.view.View;

/**
 * The chat under an opened head: what HeadWindow puts below its row of heads. One object shows
 * one chat once.
 */
interface HeadPanel {
    /** UI thread. */
    interface Listener {
        /** The chat is on the screen. */
        void shown();

        /** It must go: app lock, hidden chat, another account. */
        void closed();

        /** It cannot be shown here: open the chat in the app. */
        void failed();

        /** Whether something is now open inside the chat, which {@link #back} would close. */
        void backChanged(boolean can);

        /** It opened the app itself (the microphone needs an activity). */
        void openedApp();
    }

    /** The view of conv's chat for a window of context, or null where there is none. */
    View open(Context context, String account, String conv, Listener listener);

    /** Whether the user looks at it: only then is the chat read and typing goes to it. */
    void front(boolean focused);

    /** Back: true where it closed something of its own, else the whole panel closes. */
    boolean back();

    /** The system is short of memory. */
    void trim();

    /** The view is gone for good: what it holds is let go. */
    void close();
}
