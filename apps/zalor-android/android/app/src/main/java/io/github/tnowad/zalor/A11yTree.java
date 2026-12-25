package io.github.tnowad.zalor;

import java.text.BreakIterator;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;

/**
 * The list of virtual views Rust sends (crates/zalor-ui/src/platform/a11y_bridge.rs) and what
 * InputLayer asks of it. No Android classes, so that it is tested on any JVM (src/test).
 */
final class A11yTree {
    static final int INTS = 10;
    static final int STRINGS = 3;

    // Roles and flags, as in a11y_bridge.rs.
    static final int ROLE_OTHER = 0;
    static final int ROLE_TEXT = 1;
    static final int ROLE_BUTTON = 2;
    static final int ROLE_CHECKBOX = 3;
    static final int ROLE_SWITCH = 4;
    static final int ROLE_RADIO = 5;
    static final int ROLE_EDIT = 6;
    static final int ROLE_SLIDER = 7;
    static final int ROLE_IMAGE = 8;
    static final int ROLE_PROGRESS = 9;
    static final int ROLE_DIALOG = 10;
    static final int ROLE_LIST = 11;

    static final int CLICKABLE = 1;
    static final int FOCUSABLE = 2;
    static final int CHECKABLE = 4;
    static final int CHECKED = 8;
    static final int SELECTED = 16;
    static final int DISABLED = 32;
    static final int PASSWORD = 64;
    static final int HEADING = 128;
    static final int MULTILINE = 256;

    // AccessibilityNodeInfo.MOVEMENT_GRANULARITY_*.
    static final int BY_CHARACTER = 1;
    static final int BY_WORD = 2;
    static final int BY_LINE = 4;
    static final int BY_PARAGRAPH = 8;

    static final class Node {
        int id;
        int parent;
        int role;
        int flags;
        int left;
        int top;
        int right;
        int bottom;
        int selectionStart;
        int selectionEnd;
        String name;
        String text;
        String hint;
        final List<Integer> children = new ArrayList<>();

        boolean is(int flag) {
            return (flags & flag) != 0;
        }

        boolean sameShape(Node o) {
            return parent == o.parent && role == o.role && flags == o.flags && left == o.left
                    && top == o.top && right == o.right && bottom == o.bottom
                    && name.equals(o.name) && hint.equals(o.hint);
        }
    }

    /** What a new list changed, for the events to send. */
    static final class Diff {
        /** Something other than a field's text or selection. */
        boolean content;
        final List<Integer> texts = new ArrayList<>();
        final List<Integer> selections = new ArrayList<>();
        /** The view that just took the keyboard, or -1. */
        int focused = -1;
    }

    private Map<Integer, Node> nodes = new HashMap<>();
    private List<Node> order = new ArrayList<>();
    private int focus = -1;

    Diff load(int[] ints, String[] strings, int newFocus) {
        int count = Math.min(ints.length / INTS, strings.length / STRINGS);
        Map<Integer, Node> next = new HashMap<>();
        List<Node> list = new ArrayList<>(count);
        for (int i = 0; i < count; i++) {
            int at = i * INTS;
            Node n = new Node();
            n.id = ints[at];
            n.parent = ints[at + 1];
            n.role = ints[at + 2];
            n.flags = ints[at + 3];
            n.left = ints[at + 4];
            n.top = ints[at + 5];
            n.right = ints[at + 6];
            n.bottom = ints[at + 7];
            n.selectionStart = ints[at + 8];
            n.selectionEnd = ints[at + 9];
            n.name = text(strings[i * STRINGS]);
            n.text = text(strings[i * STRINGS + 1]);
            n.hint = text(strings[i * STRINGS + 2]);
            next.put(n.id, n);
            list.add(n);
        }
        for (Node n : list) {
            Node parent = next.get(n.parent);
            if (parent != null) {
                parent.children.add(n.id);
            } else {
                n.parent = -1;
            }
        }
        Diff diff = new Diff();
        diff.content = list.size() != order.size();
        for (int i = 0; i < list.size() && i < order.size(); i++) {
            diff.content |= list.get(i).id != order.get(i).id;
        }
        for (Node n : list) {
            Node old = nodes.get(n.id);
            if (old == null || !old.sameShape(n)) {
                diff.content = true;
            }
            if (old != null && !old.text.equals(n.text)) {
                diff.texts.add(n.id);
            }
            if (old != null && n.role == ROLE_EDIT && (old.selectionStart != n.selectionStart
                    || old.selectionEnd != n.selectionEnd)) {
                diff.selections.add(n.id);
            }
        }
        if (newFocus != focus && next.containsKey(newFocus)) {
            diff.focused = newFocus;
        }
        nodes = next;
        order = list;
        focus = newFocus;
        return diff;
    }

    private static String text(String s) {
        return s == null ? "" : s;
    }

    Node get(int id) {
        return nodes.get(id);
    }

    int focus() {
        return focus;
    }

    /** The views right under the window, in reading order. */
    List<Integer> roots() {
        List<Integer> roots = new ArrayList<>();
        for (Node n : order) {
            if (n.parent == -1) {
                roots.add(n.id);
            }
        }
        return roots;
    }

    /** The view a finger at (x, y) is on: the last drawn, deepest one there; -1 for none. */
    int hit(int x, int y) {
        for (int i = order.size() - 1; i >= 0; i--) {
            Node n = order.get(i);
            if (x >= n.left && x < n.right && y >= n.top && y < n.bottom) {
                return n.id;
            }
        }
        return -1;
    }

    void clear() {
        nodes = new HashMap<>();
        order = new ArrayList<>();
        focus = -1;
    }

    /**
     * The next or previous piece of {@code text} from {@code cursor}, as {start, end}; null at
     * the edge. A negative cursor is before the start going forward, after the end going back.
     */
    static int[] move(String text, int cursor, int granularity, boolean forward) {
        int length = text.length();
        if (length == 0) {
            return null;
        }
        int at = cursor < 0 ? (forward ? 0 : length) : Math.min(cursor, length);
        if (granularity == BY_LINE || granularity == BY_PARAGRAPH) {
            return line(text, at, forward);
        }
        BreakIterator pieces = granularity == BY_WORD
                ? BreakIterator.getWordInstance() : BreakIterator.getCharacterInstance();
        pieces.setText(text);
        int start;
        int end;
        if (forward) {
            start = at;
            while (true) {
                if (start >= length) {
                    return null;
                }
                end = pieces.following(start);
                if (granularity != BY_WORD || word(text, start, end)) {
                    return new int[] {start, end};
                }
                start = end;
            }
        }
        end = at;
        while (true) {
            if (end <= 0) {
                return null;
            }
            start = pieces.preceding(end);
            if (granularity != BY_WORD || word(text, start, end)) {
                return new int[] {start, end};
            }
            end = start;
        }
    }

    private static boolean word(String text, int start, int end) {
        for (int i = start; i < end; i++) {
            if (Character.isLetterOrDigit(text.codePointAt(i))) {
                return true;
            }
        }
        return false;
    }

    private static int[] line(String text, int at, boolean forward) {
        int length = text.length();
        if (forward) {
            int start = at;
            while (start < length && text.charAt(start) == '\n') {
                start++;
            }
            if (start >= length) {
                return null;
            }
            int end = text.indexOf('\n', start);
            return new int[] {start, end < 0 ? length : end};
        }
        int end = at;
        while (end > 0 && text.charAt(end - 1) == '\n') {
            end--;
        }
        if (end <= 0) {
            return null;
        }
        return new int[] {text.lastIndexOf('\n', end - 1) + 1, end};
    }

    static String className(int role) {
        switch (role) {
            case ROLE_TEXT:
                return "android.widget.TextView";
            case ROLE_BUTTON:
                return "android.widget.Button";
            case ROLE_CHECKBOX:
                return "android.widget.CheckBox";
            case ROLE_SWITCH:
                return "android.widget.Switch";
            case ROLE_RADIO:
                return "android.widget.RadioButton";
            case ROLE_EDIT:
                return "android.widget.EditText";
            case ROLE_SLIDER:
                return "android.widget.SeekBar";
            case ROLE_IMAGE:
                return "android.widget.ImageView";
            case ROLE_PROGRESS:
                return "android.widget.ProgressBar";
            case ROLE_LIST:
                return "android.widget.ListView";
            case ROLE_DIALOG:
                return "android.app.Dialog";
            default:
                return "android.view.View";
        }
    }
}
