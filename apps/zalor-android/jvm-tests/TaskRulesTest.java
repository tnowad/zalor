package io.github.tnowad.zalor;

/** {@link TaskRules}, run by run.sh. */
public final class TaskRulesTest {
    public static void main(String[] args) {
        String main = "io.github.tnowad.zalor.ZalorActivity";
        assert TaskRules.mainWindow(main, main);
        for (String other : new String[] {"ChatWindowActivity", "BubbleActivity",
                "HeadTrampolineActivity", "IncomingCallActivity", "PhoneContacts"}) {
            assert !TaskRules.mainWindow("io.github.tnowad.zalor." + other, main) : other;
        }
        assert !TaskRules.mainWindow(null, main);
        System.out.println("TaskRules: ok");
    }
}
