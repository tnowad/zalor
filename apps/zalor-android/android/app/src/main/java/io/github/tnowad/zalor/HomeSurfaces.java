package io.github.tnowad.zalor;

import android.content.Context;
import android.content.SharedPreferences;

/**
 * The widget and the launcher's shortcuts, filled from Rust (src/notify/home.rs); {@link Notify}
 * holds the one instance.
 */
public final class HomeSurfaces {
    private final Notify notify;
    private final Context context;

    private static native void nativeAttach(HomeSurfaces surfaces);

    HomeSurfaces(Notify notify, Context context) {
        this.notify = notify;
        this.context = context;
    }

    /** Gives Rust the object it calls. */
    void attach() {
        nativeAttach(this);
    }

    /** What the widget and the launcher show (zalor_ui::home_view); names may be empty. */
    public void home(String account, String[] hidden, String headline, String[] unread,
            String[] unreadNames, int[] counts, String[] recent, String[] recentNames,
            String[] avatars) {
        SharedPreferences preferences = notify.preferences();
        String before = preferences.getString("home_account", "");
        if (!account.equals(before)) {
            preferences.edit().putString("home_account", account).apply();
            // Another account, or none: the last one's chats stay nowhere.
            if (!before.isEmpty()) {
                notify.cancelAll();
                Shortcuts.clear(context);
            }
        }
        for (String conv : hidden) {
            notify.gone(conv);
        }
        Shortcuts.forget(context, hidden);
        ChatsWidget.update(context, headline, unread, unreadNames, counts);
        if (recent.length == 0) {
            Shortcuts.clear(context);
        } else {
            Shortcuts.set(context, recent, recentNames, avatars);
        }
    }
}
