package io.github.tnowad.zalor;

import android.content.Context;
import android.view.View;

/**
 * The chat opened under a tapped head, drawn by the surface host. Without one (and where it
 * returns null) a tap opens the chat in the app.
 *
 * <p>The caller puts the view in a focusable window of its own, below the row of heads, and
 * takes it down on back, a tap outside, the screen going off, and whenever the head goes.
 */
interface HeadPanel {
    /** conv's chat for a window of context; collapse takes the window down. */
    View open(Context context, String conv, Runnable collapse);

    /** The view is off the screen for good: what it holds is let go. */
    void close(View view);
}
