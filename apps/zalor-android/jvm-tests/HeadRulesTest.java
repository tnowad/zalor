package io.github.tnowad.zalor;

/** HeadRules: when heads show, where they go and what the badge says. */
public final class HeadRulesTest {
    public static void main(String[] args) {
        assert HeadRules.shows(true, true, false, false);
        assert !HeadRules.shows(false, true, false, false) : "off by default";
        assert !HeadRules.shows(true, false, false, false) : "without the permission";
        assert !HeadRules.shows(true, true, true, false) : "with a passcode";
        assert !HeadRules.shows(true, true, false, true) : "over zalor or its call screen";
        // Bubbles stay wherever heads cannot show.
        assert HeadRules.replacesBubbles(true, true, false);
        assert !HeadRules.replacesBubbles(true, false, false);
        assert !HeadRules.replacesBubbles(true, true, true);
        assert !HeadRules.replacesBubbles(false, true, false);
        // Never allowed yet: the switch waits. Allowed before: it goes off.
        assert !HeadRules.revoked(true, false, false);
        assert HeadRules.revoked(true, false, true);
        assert !HeadRules.revoked(true, true, true);
        assert !HeadRules.revoked(false, false, true);

        assert HeadRules.side(100, 1000, 0, 500) == HeadRules.LEFT;
        assert HeadRules.side(900, 1000, 0, 500) == HeadRules.RIGHT;
        assert HeadRules.side(100, 1000, 600, 500) == HeadRules.RIGHT : "a swipe";
        assert HeadRules.side(900, 1000, -600, 500) == HeadRules.LEFT;
        assert HeadRules.x(HeadRules.LEFT, 1000, 64) == 0;
        assert HeadRules.x(HeadRules.RIGHT, 1000, 64) == 936;

        // Half way down stays half way down on a screen turned on its side.
        float half = HeadRules.fraction(1050, 100, 2100, 100);
        assert half == 0.5f;
        assert HeadRules.y(half, 100, 2100, 100) == 1050;
        assert HeadRules.y(half, 50, 1050, 100) == 500;
        assert HeadRules.fraction(-50, 100, 2100, 100) == 0;
        assert HeadRules.fraction(5000, 100, 2100, 100) == 1;
        assert HeadRules.fraction(10, 100, 150, 100) == 0 : "no room at all";
        assert HeadRules.y(2, 100, 2100, 100) == 2000;

        assert HeadRules.columnTop(500, 3, 100, 10, 0, 2000) == 500;
        assert HeadRules.columnTop(1900, 3, 100, 10, 0, 2000) == 1680 : "moved up to fit";
        assert HeadRules.columnTop(50, 3, 100, 10, 40, 200) == 40 : "never above the top";

        assert HeadRules.top(500, 0, 100, 10) == 500;
        assert HeadRules.top(500, 1, 100, 10) == 610 : "below, not on, the one before";
        assert HeadRules.top(500, 2, 100, 10) == 720;

        assert HeadRules.captured(500, 1900, 500, 1950, 80);
        assert !HeadRules.captured(500, 1800, 500, 1950, 80);

        assert HeadRules.badge(0).isEmpty();
        assert HeadRules.badge(7).equals("7");
        assert HeadRules.badge(100).equals("99+");
        assert HeadRules.panelCoversHeads(true, false, false);
        assert !HeadRules.panelCoversHeads(true, true, false) : "set aside: heads lead back";
        assert HeadRules.panelCoversHeads(true, true, true) : "nothing over the call screen";
        assert !HeadRules.panelCoversHeads(false, false, false);
        System.out.println("HeadRules: ok");
    }
}
