package io.github.tnowad.zalor;

/** Run by jvm-tests/run.sh. */
public final class CallRouteTest {
    public static void main(String[] args) {
        int phone = CallRoute.bit(CallRoute.EARPIECE) | CallRoute.bit(CallRoute.SPEAKER);
        check(CallRoute.privateRoute(phone, CallRoute.NONE) == CallRoute.EARPIECE);
        int headsets = phone | CallRoute.bit(CallRoute.WIRED) | CallRoute.bit(CallRoute.BLUETOOTH);
        check(CallRoute.privateRoute(headsets, CallRoute.NONE) == CallRoute.BLUETOOTH);
        check(CallRoute.privateRoute(headsets, CallRoute.WIRED) == CallRoute.WIRED);
        check(CallRoute.privateRoute(headsets, CallRoute.EARPIECE) == CallRoute.EARPIECE);
        // What was picked and went away, and the loudspeaker, are not private routes.
        check(CallRoute.privateRoute(phone, CallRoute.BLUETOOTH) == CallRoute.EARPIECE);
        check(CallRoute.privateRoute(headsets, CallRoute.SPEAKER) == CallRoute.BLUETOOTH);
        check(CallRoute.privateRoute(CallRoute.bit(CallRoute.SPEAKER), CallRoute.NONE)
                == CallRoute.NONE);
        check(CallRoute.pack(CallRoute.NONE, phone) == phone);
        check(CallRoute.pack(CallRoute.SPEAKER, phone) == (2 << 8 | phone));
    }

    private static void check(boolean holds) {
        if (!holds) {
            throw new AssertionError();
        }
    }
}
