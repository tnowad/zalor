package io.github.tnowad.zalor;

import java.util.Arrays;

/** A11yTree on a plain JVM (run.sh). */
public final class A11yTreeTest {
    public static void main(String[] args) {
        aListBecomesATree();
        aFingerFindsTheDeepestLastView();
        onlyWhatChangedIsReported();
        textIsReadByCharacterWordAndLine();
        theSystemIsToldOfJumpsOnly();
        System.out.println("A11yTree and MediaClock: ok");
    }

    private static int[] ints(int[]... nodes) {
        int[] all = new int[nodes.length * A11yTree.INTS];
        for (int i = 0; i < nodes.length; i++) {
            System.arraycopy(nodes[i], 0, all, i * A11yTree.INTS, A11yTree.INTS);
        }
        return all;
    }

    private static int[] node(int id, int parent, int role, int top, int bottom) {
        return new int[] {id, parent, role, 0, 0, top, 100, bottom, -1, -1};
    }

    private static String[] words(String... names) {
        String[] all = new String[names.length * A11yTree.STRINGS];
        for (int i = 0; i < names.length; i++) {
            all[i * A11yTree.STRINGS] = names[i];
        }
        return all;
    }

    private static void aListBecomesATree() {
        A11yTree tree = new A11yTree();
        tree.load(ints(node(1, -1, A11yTree.ROLE_BUTTON, 0, 10),
                node(2, 1, A11yTree.ROLE_TEXT, 0, 10),
                node(3, 99, A11yTree.ROLE_TEXT, 10, 20)), words("a", "b", "c"), -1);
        equal(Arrays.asList(1, 3), tree.roots());
        equal(Arrays.asList(2), tree.get(1).children);
        equal(-1, tree.get(3).parent);
        // Short arrays are cut, not read past.
        tree.load(new int[] {1, 2}, new String[0], -1);
        equal(0, tree.roots().size());
    }

    private static void aFingerFindsTheDeepestLastView() {
        A11yTree tree = new A11yTree();
        tree.load(ints(node(1, -1, A11yTree.ROLE_OTHER, 0, 100),
                node(2, 1, A11yTree.ROLE_BUTTON, 0, 50),
                node(3, -1, A11yTree.ROLE_DIALOG, 40, 60)), words("", "", ""), -1);
        equal(2, tree.hit(5, 5));
        equal(3, tree.hit(5, 45));
        equal(1, tree.hit(5, 80));
        equal(-1, tree.hit(5, 100));
        tree.clear();
        equal(-1, tree.hit(5, 5));
    }

    private static void onlyWhatChangedIsReported() {
        A11yTree tree = new A11yTree();
        int[] edit = node(1, -1, A11yTree.ROLE_EDIT, 0, 10);
        String[] words = {"Tin nhắn", "a", ""};
        check(tree.load(ints(edit), words, -1).content);
        A11yTree.Diff same = tree.load(ints(edit), words, -1);
        check(!same.content && same.texts.isEmpty() && same.focused == -1);
        edit[8] = 2;
        edit[9] = 2;
        words[1] = "ab";
        A11yTree.Diff typed = tree.load(ints(edit), words, 1);
        check(!typed.content);
        equal(Arrays.asList(1), typed.texts);
        equal(Arrays.asList(1), typed.selections);
        equal(1, typed.focused);
        check(tree.load(new int[0], new String[0], -1).content);
    }

    private static void textIsReadByCharacterWordAndLine() {
        String text = "Xin chào, 👋 bạn\nhai";
        piece("X", text, -1, A11yTree.BY_CHARACTER, true);
        piece("Xin", text, -1, A11yTree.BY_WORD, true);
        piece("chào", text, 3, A11yTree.BY_WORD, true);
        // The comma and the hand are passed over.
        piece("bạn", text, 8, A11yTree.BY_WORD, true);
        piece("👋", text, 10, A11yTree.BY_CHARACTER, true);
        piece("hai", text, -1, A11yTree.BY_LINE, false);
        piece("Xin chào, 👋 bạn", text, -1, A11yTree.BY_LINE, true);
        piece("hai", text, 16, A11yTree.BY_PARAGRAPH, true);
        piece("chào", text, 8, A11yTree.BY_WORD, false);
        check(A11yTree.move(text, text.length(), A11yTree.BY_WORD, true) == null);
        check(A11yTree.move(text, 0, A11yTree.BY_CHARACTER, false) == null);
        check(A11yTree.move("", -1, A11yTree.BY_LINE, true) == null);
    }

    private static void theSystemIsToldOfJumpsOnly() {
        MediaClock clock = new MediaClock();
        check(clock.news(1, 9000, 0, true, 1, 100));
        check(!clock.news(1, 9000, 2000, true, 1, 2100));
        check(clock.news(1, 9000, 6000, true, 1, 2200));
        check(clock.news(1, 9000, 6000, false, 1, 2300));
        check(!clock.news(1, 9000, 6000, false, 1, 90000));
        check(clock.news(2, 9000, 6000, false, 1, 90000));
        clock.forget();
        check(clock.news(2, 9000, 6000, false, 1, 90000));
    }

    private static void piece(String expected, String text, int cursor, int by, boolean forward) {
        int[] at = A11yTree.move(text, cursor, by, forward);
        check(at != null);
        equal(expected, text.substring(at[0], at[1]));
    }

    private static void equal(Object expected, Object actual) {
        if (!expected.equals(actual)) {
            throw new AssertionError("expected " + expected + ", got " + actual);
        }
    }

    private static void check(boolean that) {
        if (!that) {
            throw new AssertionError();
        }
    }
}
