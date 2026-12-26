package io.github.tnowad.zalor;

/**
 * Where a call's sound can go, as CallAudio, CallTelecom and the route menus name it. A set of
 * routes is a mask of {@link #bit}s. No Android here (jvm-tests).
 */
final class CallRoute {
    static final int NONE = -1;
    static final int EARPIECE = 0;
    static final int SPEAKER = 1;
    static final int WIRED = 2;
    static final int BLUETOOTH = 3;
    static final int COUNT = 4;

    static int bit(int route) {
        return route < 0 ? 0 : 1 << route;
    }

    static boolean has(int mask, int route) {
        return (mask & bit(route)) != 0;
    }

    /**
     * The output to use without the loudspeaker: {@code picked} while it is there, else a
     * Bluetooth headset, a wired one, the earpiece.
     */
    static int privateRoute(int mask, int picked) {
        if (picked != SPEAKER && has(mask, picked)) {
            return picked;
        }
        for (int route : new int[] {BLUETOOTH, WIRED, EARPIECE}) {
            if (has(mask, route)) {
                return route;
            }
        }
        return NONE;
    }

    /** The current route and those available in one number, for Rust. */
    static int pack(int current, int mask) {
        return (current + 1) << 8 | mask;
    }

    private CallRoute() {}
}
