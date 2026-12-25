package io.github.tnowad.zalor;

/**
 * Whether the system has to be told where a voice message is: it counts on by itself while one
 * plays, so only a jump is news. No Android classes (jvm-tests).
 */
final class MediaClock {
    /** How far the player may drift from the system's count. */
    static final long DRIFT_MS = 1000;

    private long id;
    private long length;
    private long position;
    private long at;
    private boolean playing;
    private boolean told;

    boolean news(long newId, long newLength, long newPosition, boolean isPlaying, long now) {
        long expected = playing ? position + (now - at) : position;
        if (told && id == newId && length == newLength && playing == isPlaying
                && Math.abs(expected - newPosition) <= DRIFT_MS) {
            return false;
        }
        told = true;
        id = newId;
        length = newLength;
        position = newPosition;
        playing = isPlaying;
        at = now;
        return true;
    }

    void forget() {
        told = false;
    }
}
