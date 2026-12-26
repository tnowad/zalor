package io.github.tnowad.zalor;

/** MediaClock and VoiceRules (run.sh). */
public final class VoiceTest {
    public static void main(String[] args) {
        focus();
        speeds();
        clock();
        System.out.println("voice: ok");
    }

    private static void focus() {
        VoiceRules rules = new VoiceRules();
        // A call rings over a message, and ends.
        assert rules.focus(VoiceRules.LOSS_TRANSIENT, true) == VoiceRules.PAUSE;
        assert rules.waiting();
        assert rules.focus(VoiceRules.GAIN, false) == VoiceRules.RESUME;
        assert !rules.waiting();
        // A prompt that would have it turned down pauses it too.
        assert rules.focus(VoiceRules.LOSS_TRANSIENT_CAN_DUCK, true) == VoiceRules.PAUSE;
        assert rules.focus(VoiceRules.LOSS_TRANSIENT, false) == VoiceRules.NOTHING;
        assert rules.waiting();
        // The user's own pause meanwhile: nothing goes on by itself.
        rules.cancel();
        assert rules.focus(VoiceRules.GAIN, false) == VoiceRules.NOTHING;
        // What was paused already does not start.
        assert rules.focus(VoiceRules.LOSS_TRANSIENT, false) == VoiceRules.NOTHING;
        assert rules.focus(VoiceRules.GAIN, false) == VoiceRules.NOTHING;
        // Another player takes over for good.
        rules.focus(VoiceRules.LOSS_TRANSIENT, true);
        assert rules.focus(VoiceRules.LOSS, false) == VoiceRules.PAUSE;
        assert rules.focus(VoiceRules.GAIN, false) == VoiceRules.NOTHING;
    }

    private static void speeds() {
        assert VoiceRules.faster(100) == 150;
        assert VoiceRules.faster(150) == 200;
        assert VoiceRules.faster(200) == 100;
        assert VoiceRules.speed(100).equals("1\u00d7");
        assert VoiceRules.speed(150).equals("1.5\u00d7");
        assert VoiceRules.speed(200).equals("2\u00d7");
    }

    private static void clock() {
        MediaClock clock = new MediaClock();
        assert clock.news(1, 60_000, 0, true, 1, 0);
        // Twice as fast is news once, and counted on from then.
        assert clock.news(1, 60_000, 5000, true, 2, 5000);
        assert !clock.news(1, 60_000, 15_000, true, 2, 10_000);
        assert clock.news(1, 60_000, 30_000, true, 2, 11_000);
    }
}
