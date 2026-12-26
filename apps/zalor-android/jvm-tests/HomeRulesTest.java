package io.github.tnowad.zalor;

/** HomeRules, on the JDK alone (run.sh). */
public final class HomeRulesTest {
    public static void main(String[] args) {
        long now = 1_000_000_000L;
        check(!HomeRules.stale(now, now), "just written");
        check(!HomeRules.stale(now, now - HomeRules.STALE_MS + 1), "not yet old");
        check(HomeRules.stale(now, now - HomeRules.STALE_MS), "old");
        check(HomeRules.stale(now, now + 1), "the clock went back");

        check(HomeRules.nextMute(HomeRules.MUTE_OFF, 0, now) == HomeRules.MUTE_HOUR, "off");
        check(HomeRules.nextMute(HomeRules.MUTE_HOUR, now + 5, now) == HomeRules.MUTE_MORNING,
                "hour");
        check(HomeRules.nextMute(HomeRules.MUTE_MORNING, now + 5, now) == HomeRules.MUTE_OFF,
                "morning");
        check(HomeRules.nextMute(HomeRules.MUTE_HOUR, now, now) == HomeRules.MUTE_HOUR,
                "run out");

        check(HomeRules.muteUntil(HomeRules.MUTE_OFF, now, now + 9) == 0, "unmuted");
        check(HomeRules.muteUntil(HomeRules.MUTE_HOUR, now, now + 9) == now + HomeRules.HOUR_MS,
                "an hour");
        check(HomeRules.muteUntil(HomeRules.MUTE_MORNING, now, now + 9) == now + 9, "until 8");
        StringBuilder ran = new StringBuilder();
        check(!HomeRules.each(() -> ran.append('a'), () -> {
            throw new IllegalArgumentException();
        }, () -> ran.append('c')), "a failure is told");
        check(ran.toString().equals("ac"), "the later steps still run");
        check(HomeRules.each(() -> ran.append('d')), "all ran");
        check(!HomeRules.all(() -> false, () -> ran.append('e') != null), "one not done");
        check(!HomeRules.all(() -> {
            throw new IllegalStateException();
        }, () -> ran.append('f') != null), "one failed");
        check(ran.toString().equals("acdef"), "every step ran");
        check(HomeRules.all(() -> true), "all done");
        System.out.println("HomeRulesTest: ok");
    }

    private static void check(boolean ok, String what) {
        if (!ok) {
            throw new AssertionError(what);
        }
    }
}
