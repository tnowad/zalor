package io.github.tnowad.zalor;

import java.util.ArrayList;
import java.util.List;
import java.util.TimeZone;

/**
 * One alarm of {@link ReminderAlarms} and the sums on them, apart from the system's classes.
 * The same sums as {@code Alarm} and {@code civil::to_utc} of zalor-model, which has the tests.
 */
final class AlarmTimes {
    /** As {@link #local}: a moment, not a time of day. */
    static final long MOMENT = Long.MIN_VALUE;
    /** An alarm may come this much before its time and still be that time's. */
    static final long EARLY_MS = 60_000;
    /** A time already due rings this much later: a running zalor says it first itself. */
    static final long GRACE_MS = 2 * 60_000;

    /** When, in Unix milliseconds. */
    final long at;
    /** The local date and time meant, as milliseconds since 1970 on the local clock. */
    final long local;

    AlarmTimes(long at, long local) {
        this.at = at;
        this.local = local;
    }

    /** This alarm with the phone in {@code zone}. */
    AlarmTimes in(TimeZone zone) {
        if (local == MOMENT) {
            return this;
        }
        long guess = local - zone.getOffset(local);
        return new AlarmTimes(local - zone.getOffset(guess), local);
    }

    /** After the clock was set back, what was told later than now does not hold times back. */
    static long told(long told, long now) {
        return Math.min(told, now + EARLY_MS);
    }

    static long ringAt(long at, long now) {
        return at > now ? at : now + GRACE_MS;
    }

    static String write(List<AlarmTimes> alarms) {
        StringBuilder out = new StringBuilder();
        for (AlarmTimes alarm : alarms) {
            out.append(alarm.at);
            if (alarm.local != MOMENT) {
                out.append('/').append(alarm.local);
            }
            out.append(' ');
        }
        return out.toString();
    }

    static List<AlarmTimes> read(String text) {
        List<AlarmTimes> alarms = new ArrayList<>();
        for (String word : text.split(" ")) {
            int slash = word.indexOf('/');
            try {
                long at = Long.parseLong(slash < 0 ? word : word.substring(0, slash));
                long local = slash < 0 ? MOMENT : Long.parseLong(word.substring(slash + 1));
                alarms.add(new AlarmTimes(at, local));
            } catch (NumberFormatException e) {
                // The empty list.
            }
        }
        return alarms;
    }
}
