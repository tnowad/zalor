package io.github.tnowad.zalor;

/** When chat heads show and where they sit (ChatHeads). Plain Java: jvm-tests run it. */
final class HeadRules {
    static final int LEFT = 0;
    static final int RIGHT = 1;

    private HeadRules() {}

    /** No head with an app passcode, nor over zalor's own screens or its call screen. */
    static boolean shows(boolean enabled, boolean permitted, boolean passcode, boolean inFront) {
        return replacesBubbles(enabled, permitted, passcode) && !inFront;
    }

    /**
     * The opened chat hides the small heads, unless it stands aside for a picker alone: then
     * they are the way back to it.
     */
    static boolean panelCoversHeads(boolean opened, boolean picker, boolean callScreen) {
        return opened && (!picker || callScreen);
    }

    /** While heads can show, notifications carry no bubble: one chat is never both. */
    static boolean replacesBubbles(boolean enabled, boolean permitted, boolean passcode) {
        return enabled && permitted && !passcode;
    }

    /** The permission was taken away: the switch goes off rather than wait silently. */
    static boolean revoked(boolean enabled, boolean permitted, boolean wasPermitted) {
        return enabled && !permitted && wasPermitted;
    }

    /** The edge a released head goes to: where a fast enough swipe points, else the nearer. */
    static int side(float centreX, int width, float velocityX, float fling) {
        if (Math.abs(velocityX) >= fling) {
            return velocityX < 0 ? LEFT : RIGHT;
        }
        return centreX * 2 < width ? LEFT : RIGHT;
    }

    static int x(int side, int width, int size) {
        return side == LEFT ? 0 : Math.max(0, width - size);
    }

    /**
     * The height is kept as a share of the free room, so that it survives rotation and a fold.
     * top and bottom bound the room a head may take.
     */
    static float fraction(int y, int top, int bottom, int size) {
        int room = bottom - top - size;
        if (room <= 0) {
            return 0;
        }
        return clamp((y - top) / (float) room, 0, 1);
    }

    static int y(float fraction, int top, int bottom, int size) {
        int room = Math.max(0, bottom - top - size);
        return top + Math.round(clamp(fraction, 0, 1) * room);
    }

    /** The first head's height, moved up where the column below it would leave the screen. */
    static int columnTop(int y, int count, int size, int gap, int top, int bottom) {
        int column = count * size + Math.max(0, count - 1) * gap;
        return Math.max(top, Math.min(y, bottom - column));
    }

    /** The top of the head at index in a column that starts at columnTop. */
    static int top(int columnTop, int index, int size, int gap) {
        return columnTop + index * (size + gap);
    }

    /** Whether a head dragged to (x, y) is taken by the close target at (tx, ty). */
    static boolean captured(float x, float y, float tx, float ty, float radius) {
        return Math.hypot(x - tx, y - ty) <= radius;
    }

    /** The badge's text; empty for none. */
    static String badge(int unread) {
        if (unread <= 0) {
            return "";
        }
        return unread > 99 ? "99+" : String.valueOf(unread);
    }

    private static float clamp(float v, float low, float high) {
        return Math.max(low, Math.min(high, v));
    }
}
