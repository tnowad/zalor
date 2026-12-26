package io.github.tnowad.zalor;

/**
 * What a playing voice message does when the audio focus changes hands, and the speeds of the
 * notification's button. No Android classes (jvm-tests).
 */
final class VoiceRules {
    // AudioManager's numbers.
    static final int GAIN = 1;
    static final int LOSS = -1;
    static final int LOSS_TRANSIENT = -2;
    static final int LOSS_TRANSIENT_CAN_DUCK = -3;

    static final int NOTHING = 0;
    static final int PAUSE = 1;
    static final int RESUME = 2;

    private boolean waiting;

    /**
     * Speech is paused and not turned down, so that nothing of it is missed. What a passing
     * sound (a call, a route's prompt) paused goes on when it is over.
     */
    int focus(int change, boolean playing) {
        if (change == LOSS_TRANSIENT || change == LOSS_TRANSIENT_CAN_DUCK) {
            waiting |= playing;
            return playing ? PAUSE : NOTHING;
        }
        if (change == LOSS) {
            waiting = false;
            return PAUSE;
        }
        boolean resume = waiting && change == GAIN;
        waiting = false;
        return resume ? RESUME : NOTHING;
    }

    /** Whether it is to go on by itself: the focus is kept for that. */
    boolean waiting() {
        return waiting;
    }

    /** A pause or a play of the user's own, or the headphones gone: nothing goes on by itself. */
    void cancel() {
        waiting = false;
    }

    /** The speed after {@code percent}, in percent. */
    static int faster(int percent) {
        return percent < 150 ? 150 : percent < 200 ? 200 : 100;
    }

    static String speed(int percent) {
        return (percent % 100 == 0 ? String.valueOf(percent / 100)
                : String.valueOf(percent / 100.0)) + "\u00d7";
    }
}
