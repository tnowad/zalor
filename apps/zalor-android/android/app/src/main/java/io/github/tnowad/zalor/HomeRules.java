package io.github.tnowad.zalor;

/** What the widgets and tiles decide by themselves. Plain Java: jvm-tests run it. */
final class HomeRules {
    /** Older than this and a widget says so. */
    static final long STALE_MS = 30 * 60 * 1000L;
    static final long HOUR_MS = 60 * 60 * 1000L;

    /** The mute tile's steps, in the order taps go through them. */
    static final int MUTE_OFF = 0;
    static final int MUTE_HOUR = 1;
    static final int MUTE_MORNING = 2;

    private HomeRules() {}

    /**
     * Runs every step: one that fails does not keep the later ones from taking names away.
     * False if any failed.
     */
    static boolean each(Runnable... steps) {
        boolean all = true;
        for (Runnable step : steps) {
            try {
                step.run();
            } catch (RuntimeException e) {
                all = false;
            }
        }
        return all;
    }

    /** {@link #each} for steps that say whether they are done: false if one is not. */
    static boolean all(java.util.function.BooleanSupplier... steps) {
        boolean all = true;
        for (java.util.function.BooleanSupplier step : steps) {
            try {
                all &= step.getAsBoolean();
            } catch (RuntimeException e) {
                all = false;
            }
        }
        return all;
    }

    /** A time in the future is a clock set back: nothing is known about the age then either. */
    static boolean stale(long now, long at) {
        return now - at >= STALE_MS || now < at;
    }

    /** The step a tap goes to. A mute that has run out counts as off. */
    static int nextMute(int step, long until, long now) {
        if (until <= now) {
            return MUTE_HOUR;
        }
        return step == MUTE_HOUR ? MUTE_MORNING : MUTE_OFF;
    }

    /** Until when that step mutes; 0 is not. morning: the next 8:00 local time. */
    static long muteUntil(int step, long now, long morning) {
        if (step == MUTE_HOUR) {
            return now + HOUR_MS;
        }
        return step == MUTE_MORNING ? morning : 0;
    }
}
