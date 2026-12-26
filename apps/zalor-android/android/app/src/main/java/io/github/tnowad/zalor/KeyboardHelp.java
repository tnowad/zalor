package io.github.tnowad.zalor;

import android.view.KeyboardShortcutGroup;
import android.view.KeyboardShortcutInfo;
import java.util.ArrayList;
import java.util.List;

/**
 * The system's keyboard shortcut helper (Meta+/): the keys zalor answers to, as its own help
 * (Ctrl+/) lists them (crates/zalor-ui/src/platform/desktop_mode.rs).
 */
final class KeyboardHelp {
    /** Lines of group, label, key code and meta state, parted by U+001F. */
    private static native String[] nativeRows();

    private KeyboardHelp() {
    }

    static void add(List<KeyboardShortcutGroup> groups) {
        String[] rows = nativeRows();
        if (rows == null) {
            return;
        }
        KeyboardShortcutGroup group = null;
        for (String row : rows) {
            String[] at = row.split("\u001f", -1);
            if (at.length != 4) {
                continue;
            }
            if (group == null || !group.getLabel().toString().equals(at[0])) {
                group = new KeyboardShortcutGroup(at[0], new ArrayList<>());
                groups.add(group);
            }
            group.addItem(new KeyboardShortcutInfo(
                    at[1], Integer.parseInt(at[2]), Integer.parseInt(at[3])));
        }
    }
}
