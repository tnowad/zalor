package io.github.tnowad.zalor;

import android.annotation.SuppressLint;
import android.annotation.TargetApi;
import android.content.ComponentName;
import android.content.Context;
import android.content.SharedPreferences;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.OutcomeReceiver;
import android.telecom.CallAttributes;
import android.telecom.CallAudioState;
import android.telecom.CallControl;
import android.telecom.CallControlCallback;
import android.telecom.CallEndpoint;
import android.telecom.CallEventCallback;
import android.telecom.CallException;
import android.telecom.Connection;
import android.telecom.DisconnectCause;
import android.telecom.PhoneAccount;
import android.telecom.PhoneAccountHandle;
import android.telecom.TelecomManager;
import android.telecom.VideoProfile;
import android.util.Log;

import java.util.List;
import java.util.concurrent.Executor;
import java.util.function.Consumer;

/**
 * The system's call handling ("Use system call handling", off by default): the one running call
 * is registered with Telecom, by {@code TelecomManager.addCall} from Android 14 and as a
 * self-managed {@link ZalorConnectionService} before. A headset or car then answers and hangs up,
 * a phone call holds it, and the system routes its sound.
 *
 * <p>Nothing depends on it. Where registering or the call fails, {@link #routing} turns false and
 * the call goes on as it does with the setting off. No call-log access is asked for, and the calls
 * stay out of the system's call log.
 */
final class CallTelecom {
    /** What the system asks of the call. Main thread. */
    interface Calls {
        /** A headset, car or watch answered. */
        void telecomAnswer(int call);

        /** It declined the ringing call, or hung up the running one. */
        void telecomHangUp(boolean ringing, int call);

        void telecomHold(boolean on);

        void telecomMute(boolean on);

        void telecomSilence();

        /** The system took the call, or gave it up, or moved its sound. */
        void telecomChanged();
    }

    private static final String TAG = "zalor";
    private static final String PREFERENCES = "calls";
    private static final String KEY = "system_call_handling";
    /** No answer from Telecom within this is a failure. */
    private static final long ADD_MS = 5000;
    private static final Handler MAIN = new Handler(Looper.getMainLooper());

    /** The call Telecom is told of; main thread only, as is all of it. */
    private static CallTelecom session;
    /** CallAudio's re-routing, while its call runs. */
    private static volatile Runnable audio;
    private static volatile boolean routing;
    private static volatile int route = CallRoute.NONE;
    private static volatile int routes;

    private final Context context;
    private final Calls calls;
    private final int id;
    private final boolean incoming;
    private final boolean video;
    private boolean answered;
    /** What Telecom is to have. */
    private boolean held;
    /** The app's own hold button, as last seen. */
    private boolean appHeld;
    private boolean added;
    private boolean failed;
    private boolean over;
    private Boolean muted;
    /** For the connection the service makes. */
    private String name;
    /** Before Android 14, or with its service. */
    private Connection connection;
    /** {@link Modern} from Android 14. */
    private Modern modern;
    private final Runnable late = () -> fail("no answer from Telecom");

    private CallTelecom(Context context, Calls calls, int id, boolean incoming, boolean video) {
        this.context = context;
        this.calls = calls;
        this.id = id;
        this.incoming = incoming;
        this.video = video;
    }

    private static SharedPreferences preferences(Context context) {
        return context.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE);
    }

    static boolean supported(Context context) {
        return context.getSystemService(TelecomManager.class) != null;
    }

    static boolean enabled(Context context) {
        return preferences(context).getBoolean(KEY, false);
    }

    /** Takes effect with the next call. */
    static void setEnabled(Context context, boolean on) {
        preferences(context).edit().putBoolean(KEY, on).apply();
    }

    /** Whether the system routes the call's sound now. Any thread. */
    static boolean routing() {
        return routing;
    }

    /** The {@link CallRoute} in use while {@link #routing}. */
    static int route() {
        return route;
    }

    /** The mask of {@link CallRoute}s while {@link #routing}. */
    static int routes() {
        return routes;
    }

    /** Has {@code changed} run on the main thread when the three above change; null: no more. */
    static void watch(Runnable changed) {
        audio = changed;
    }

    static void requestRoute(int wanted) {
        MAIN.post(() -> {
            CallTelecom call = session;
            if (call != null && routing) {
                call.ask(wanted);
            }
        });
    }

    /** A call rings. Any thread, as are the four below; they run in the order made. */
    static void ringing(Context context, Calls calls, int id, String name, boolean video) {
        MAIN.post(() -> {
            if (session == null && enabled(context)) {
                session = new CallTelecom(context, calls, id, true, video);
                session.register(name);
            }
        });
    }

    /**
     * A call was placed or answered; told again at each change. One that rang here without
     * Telecom is registered as one placed, so that it is not rung again.
     */
    static void running(Context context, Calls calls, String name, boolean video,
            boolean connected, boolean hold) {
        MAIN.post(() -> {
            if (session == null) {
                if (!enabled(context)) {
                    return;
                }
                session = new CallTelecom(context, calls, 0, false, video);
                session.answered = connected;
                session.held = hold;
                session.appHeld = hold;
                session.register(name);
            } else {
                // One that rang here is taken; one placed is answered when it connects.
                if (session.incoming || connected) {
                    session.answer();
                }
                if (session.appHeld != hold) {
                    session.appHeld = hold;
                    session.hold(hold);
                }
            }
        });
    }

    /** The ringing stopped with no call running: declined, missed or answered elsewhere. */
    static void rungOut() {
        MAIN.post(() -> {
            if (session != null && session.incoming && !session.answered) {
                session.finish(DisconnectCause.REJECTED);
            }
        });
    }

    static void ended() {
        MAIN.post(() -> {
            if (session != null) {
                session.finish(DisconnectCause.LOCAL);
            }
        });
    }

    // ---- registering ----------------------------------------------------------------------------

    /** Car kits show the address where they ignore the name. It identifies nobody. */
    private static Uri address() {
        return Uri.fromParts("sip", "call@zalor.invalid", null);
    }

    @SuppressLint("MissingPermission") // placeCall of our own self-managed account
    private void register(String name) {
        MAIN.postDelayed(late, ADD_MS);
        try {
            TelecomManager manager = context.getSystemService(TelecomManager.class);
            if (Build.VERSION.SDK_INT >= 34) {
                modern = new Modern(this);
                modern.add(manager, name);
                return;
            }
            PhoneAccountHandle handle = new PhoneAccountHandle(
                    new ComponentName(context, ZalorConnectionService.class), "calls");
            manager.registerPhoneAccount(PhoneAccount.builder(handle, "zalor")
                    .setCapabilities(PhoneAccount.CAPABILITY_SELF_MANAGED)
                    .addSupportedUriScheme(PhoneAccount.SCHEME_SIP)
                    .build());
            this.name = name;
            Bundle extras = new Bundle();
            extras.putParcelable(TelecomManager.EXTRA_PHONE_ACCOUNT_HANDLE, handle);
            if (incoming) {
                extras.putParcelable(TelecomManager.EXTRA_INCOMING_CALL_ADDRESS, address());
                manager.addNewIncomingCall(handle, extras);
            } else {
                manager.placeCall(address(), extras);
            }
        } catch (RuntimeException e) {
            fail(e.toString());
        }
    }

    /** ZalorConnectionService: Telecom wants the connection of our call. Null: there is none. */
    static Connection connection() {
        CallTelecom call = session;
        if (call == null || call.failed || call.connection != null || Build.VERSION.SDK_INT >= 34) {
            return null;
        }
        Connection made = call.newConnection();
        call.connection = made;
        // After this returns, so that Telecom has the connection.
        MAIN.post(call::taken);
        return made;
    }

    /** ZalorConnectionService: the system refused the call (another emergency call, say). */
    static void refused() {
        if (session != null) {
            session.fail("the system refused the call");
        }
    }

    private Connection newConnection() {
        Connection made = new Connection() {
            @Override
            public void onShowIncomingCallUi() {
                // The ringing notification is up already.
            }

            @Override
            public void onAnswer() {
                answerFromSystem();
            }

            @Override
            public void onAnswer(int videoState) {
                answerFromSystem();
            }

            @Override
            public void onReject() {
                hangUpFromSystem();
            }

            @Override
            public void onDisconnect() {
                hangUpFromSystem();
            }

            @Override
            public void onAbort() {
                hangUpFromSystem();
            }

            @Override
            public void onHold() {
                holdFromSystem(true);
            }

            @Override
            public void onUnhold() {
                holdFromSystem(false);
            }

            @Override
            public void onSilence() {
                calls.telecomSilence();
            }

            @Override
            @SuppressWarnings("deprecation") // routes before Android 14
            public void onCallAudioStateChanged(CallAudioState state) {
                routed(of(state.getRoute()), mask(state.getSupportedRouteMask()));
                mutedBySystem(state.isMuted());
            }
        };
        made.setConnectionProperties(Connection.PROPERTY_SELF_MANAGED);
        made.setConnectionCapabilities(
                Connection.CAPABILITY_HOLD | Connection.CAPABILITY_SUPPORT_HOLD);
        made.setAudioModeIsVoip(true);
        made.setVideoState(video ? VideoProfile.STATE_BIDIRECTIONAL
                : VideoProfile.STATE_AUDIO_ONLY);
        made.setAddress(address(), TelecomManager.PRESENTATION_ALLOWED);
        made.setCallerDisplayName(name, TelecomManager.PRESENTATION_ALLOWED);
        if (incoming) {
            made.setRinging();
        } else {
            made.setDialing();
        }
        return made;
    }

    @SuppressWarnings("deprecation")
    private static int of(int state) {
        switch (state) {
            case CallAudioState.ROUTE_EARPIECE:
                return CallRoute.EARPIECE;
            case CallAudioState.ROUTE_SPEAKER:
                return CallRoute.SPEAKER;
            case CallAudioState.ROUTE_WIRED_HEADSET:
                return CallRoute.WIRED;
            case CallAudioState.ROUTE_BLUETOOTH:
                return CallRoute.BLUETOOTH;
            default:
                return CallRoute.NONE;
        }
    }

    @SuppressWarnings("deprecation")
    private static int mask(int states) {
        int mask = 0;
        for (int state : new int[] {CallAudioState.ROUTE_EARPIECE, CallAudioState.ROUTE_SPEAKER,
                CallAudioState.ROUTE_WIRED_HEADSET, CallAudioState.ROUTE_BLUETOOTH}) {
            if ((states & state) != 0) {
                mask |= CallRoute.bit(of(state));
            }
        }
        return mask;
    }

    // ---- what the system does -------------------------------------------------------------------

    /** Telecom has the call: tells it what happened meanwhile. */
    private void taken() {
        MAIN.removeCallbacks(late);
        added = true;
        if (over) {
            disconnect(DisconnectCause.LOCAL);
            return;
        }
        if (answered) {
            activate();
        }
        if (held) {
            sendHold();
        }
        calls.telecomChanged();
    }

    private void answerFromSystem() {
        if (this != session || failed || answered || !incoming) {
            return;
        }
        answered = true;
        if (connection != null) {
            connection.setActive();
        }
        calls.telecomAnswer(id);
    }

    private void hangUpFromSystem() {
        if (this != session || failed) {
            return;
        }
        boolean ringing = incoming && !answered;
        finish(ringing ? DisconnectCause.REJECTED : DisconnectCause.LOCAL);
        calls.telecomHangUp(ringing, id);
    }

    private void holdFromSystem(boolean on) {
        if (this != session || failed) {
            return;
        }
        held = on;
        if (connection != null) {
            if (on) {
                connection.setOnHold();
            } else {
                connection.setActive();
            }
        }
        calls.telecomHold(on);
    }

    private void mutedBySystem(boolean on) {
        // The first report is the phone's state, not a button.
        boolean pressed = muted != null && muted != on;
        muted = on;
        if (this == session && !failed && pressed) {
            calls.telecomMute(on);
        }
    }

    private void routed(int now, int available) {
        if (this != session || failed) {
            return;
        }
        route = now;
        routes = available;
        routing = now != CallRoute.NONE && available != 0;
        changed();
    }

    private void changed() {
        Runnable reroute = audio;
        if (reroute != null) {
            reroute.run();
        }
        calls.telecomChanged();
    }

    // ---- what the app does ----------------------------------------------------------------------

    private void answer() {
        if (!answered) {
            answered = true;
            if (added) {
                activate();
            }
        }
    }

    private void activate() {
        if (modern != null && Build.VERSION.SDK_INT >= 34) {
            modern.activate(incoming);
        } else if (connection != null) {
            connection.setActive();
        }
    }

    private void hold(boolean on) {
        if (held != on) {
            held = on;
            if (added) {
                sendHold();
            }
        }
    }

    private void sendHold() {
        if (modern != null && Build.VERSION.SDK_INT >= 34) {
            modern.hold(held);
        } else if (connection != null) {
            if (held) {
                connection.setOnHold();
            } else {
                connection.setActive();
            }
        }
    }

    private void ask(int wanted) {
        if (modern != null && Build.VERSION.SDK_INT >= 34) {
            modern.route(wanted);
        } else if (connection != null) {
            setRoute(wanted);
        }
    }

    @SuppressWarnings("deprecation")
    private void setRoute(int wanted) {
        int[] states = {CallAudioState.ROUTE_EARPIECE, CallAudioState.ROUTE_SPEAKER,
                CallAudioState.ROUTE_WIRED_HEADSET, CallAudioState.ROUTE_BLUETOOTH};
        if (wanted >= 0 && wanted < states.length) {
            connection.setAudioRoute(states[wanted]);
        }
    }

    private void finish(int cause) {
        over = true;
        session = null;
        // Else it is disconnected when Telecom hands it over (taken).
        if (added) {
            disconnect(cause);
        }
        stopRouting();
    }

    private void disconnect(int cause) {
        MAIN.removeCallbacks(late);
        try {
            if (modern != null && Build.VERSION.SDK_INT >= 34) {
                modern.disconnect(cause);
            } else if (connection != null) {
                connection.setDisconnected(new DisconnectCause(cause));
                connection.destroy();
            }
        } catch (RuntimeException e) {
            Log.w(TAG, "Telecom did not take the call's end: " + e);
        }
    }

    private void stopRouting() {
        boolean was = routing;
        routing = false;
        route = CallRoute.NONE;
        routes = 0;
        if (was) {
            changed();
        }
    }

    /** The call goes on without Telecom; it is not tried again for this call. */
    private void fail(String why) {
        if (failed || over) {
            return;
        }
        Log.w(TAG, "system call handling failed, going on without it: " + why);
        MAIN.removeCallbacks(late);
        failed = true;
        added = false;
        if (connection != null) {
            connection.setDisconnected(new DisconnectCause(DisconnectCause.ERROR));
            connection.destroy();
            connection = null;
        }
        modern = null;
        if (this == session) {
            stopRouting();
        }
    }

    /** Android 14's side: the {@code CallControl} of a transactional call. */
    @TargetApi(34)
    private static final class Modern {
        private final CallTelecom call;
        private final Executor main = MAIN::post;
        private CallControl control;
        private List<CallEndpoint> endpoints;
        private CallEndpoint current;

        Modern(CallTelecom call) {
            this.call = call;
        }

        void add(TelecomManager manager, String name) {
            // Not the ConnectionService's own component, which only lends Telecom a way to let
            // the app open an activity.
            PhoneAccountHandle handle = new PhoneAccountHandle(
                    new ComponentName(call.context.getPackageName(), "ZalorCalls"), "calls");
            manager.registerPhoneAccount(PhoneAccount.builder(handle, "zalor")
                    .setCapabilities(PhoneAccount.CAPABILITY_SELF_MANAGED
                            | PhoneAccount.CAPABILITY_SUPPORTS_TRANSACTIONAL_OPERATIONS)
                    .build());
            CallAttributes attributes = new CallAttributes.Builder(handle,
                    call.incoming ? CallAttributes.DIRECTION_INCOMING
                            : CallAttributes.DIRECTION_OUTGOING,
                    name, address())
                    .setCallType(call.video ? CallAttributes.VIDEO_CALL
                            : CallAttributes.AUDIO_CALL)
                    .setCallCapabilities(CallAttributes.SUPPORTS_SET_INACTIVE)
                    .build();
            manager.addCall(attributes, main,
                    new OutcomeReceiver<CallControl, CallException>() {
                        @Override
                        public void onResult(CallControl result) {
                            control = result;
                            if (call.failed) {
                                disconnect(DisconnectCause.LOCAL);
                            } else {
                                call.taken();
                            }
                        }

                        @Override
                        public void onError(CallException e) {
                            call.fail("addCall: " + e.getCode());
                        }
                    }, control(), events());
        }

        private CallControlCallback control() {
            return new CallControlCallback() {
                @Override
                public void onSetActive(Consumer<Boolean> done) {
                    call.holdFromSystem(false);
                    done.accept(true);
                }

                @Override
                public void onSetInactive(Consumer<Boolean> done) {
                    call.holdFromSystem(true);
                    done.accept(true);
                }

                @Override
                public void onAnswer(int type, Consumer<Boolean> done) {
                    call.answerFromSystem();
                    done.accept(true);
                }

                @Override
                public void onDisconnect(DisconnectCause cause, Consumer<Boolean> done) {
                    done.accept(true);
                    call.hangUpFromSystem();
                }

                @Override
                public void onCallStreamingStarted(Consumer<Boolean> done) {
                    done.accept(false);
                }
            };
        }

        private CallEventCallback events() {
            return new CallEventCallback() {
                @Override
                public void onCallEndpointChanged(CallEndpoint now) {
                    current = now;
                    report();
                }

                @Override
                public void onAvailableCallEndpointsChanged(List<CallEndpoint> all) {
                    endpoints = all;
                    report();
                }

                @Override
                public void onMuteStateChanged(boolean muted) {
                    call.mutedBySystem(muted);
                }

                @Override
                public void onCallStreamingFailed(int reason) {}

                @Override
                public void onEvent(String event, Bundle extras) {}
            };
        }

        private void report() {
            if (current == null || endpoints == null) {
                return;
            }
            int mask = 0;
            for (CallEndpoint endpoint : endpoints) {
                mask |= CallRoute.bit(of(endpoint));
            }
            call.routed(of(current), mask);
        }

        private static int of(CallEndpoint endpoint) {
            switch (endpoint.getEndpointType()) {
                case CallEndpoint.TYPE_EARPIECE:
                    return CallRoute.EARPIECE;
                case CallEndpoint.TYPE_SPEAKER:
                    return CallRoute.SPEAKER;
                case CallEndpoint.TYPE_WIRED_HEADSET:
                    return CallRoute.WIRED;
                case CallEndpoint.TYPE_BLUETOOTH:
                    return CallRoute.BLUETOOTH;
                default:
                    return CallRoute.NONE;
            }
        }

        /** A refusal of one request leaves the call as it is. */
        private OutcomeReceiver<Void, CallException> logged(String what) {
            return new OutcomeReceiver<Void, CallException>() {
                @Override
                public void onResult(Void result) {}

                @Override
                public void onError(CallException e) {
                    Log.w(TAG, "Telecom refused to " + what + ": " + e.getCode());
                }
            };
        }

        void activate(boolean incoming) {
            if (incoming) {
                control.answer(call.video ? CallAttributes.VIDEO_CALL
                        : CallAttributes.AUDIO_CALL, main, logged("answer"));
            } else {
                control.setActive(main, logged("start"));
            }
        }

        void hold(boolean on) {
            if (on) {
                control.setInactive(main, logged("hold"));
            } else {
                control.setActive(main, logged("resume"));
            }
        }

        void route(int wanted) {
            if (endpoints == null) {
                return;
            }
            for (CallEndpoint endpoint : endpoints) {
                if (of(endpoint) == wanted) {
                    control.requestCallEndpointChange(endpoint, main, logged("switch the sound"));
                    return;
                }
            }
        }

        void disconnect(int cause) {
            if (control != null) {
                control.disconnect(new DisconnectCause(cause), main, logged("end the call"));
                control = null;
            }
        }
    }
}
