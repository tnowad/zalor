package io.github.tnowad.zalor.probe;

import android.annotation.TargetApi;
import android.content.ComponentName;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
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

import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.Executor;
import java.util.function.Consumer;

/**
 * The Telecom side of the fake call, by either API: {@code TelecomManager.addCall} (API 34) or a
 * self-managed {@code ConnectionService} (API 26). They need two different phone accounts.
 */
final class Telecom {
    private static final Uri ADDRESS = Uri.fromParts("sip", "testcaller@example.invalid", null);

    /** The one whose connection the ConnectionService is about to make. */
    static Telecom connecting;

    private final CallService service;
    private final boolean useAddCall;
    private final TelecomManager manager;
    private final Executor main;
    private Object control; // CallControl, API 34
    private Connection connection;
    private List<Object> endpoints = new ArrayList<>(); // CallEndpoint, API 34
    private Object endpoint;
    private int nextRoute;
    private boolean over;

    Telecom(CallService service, boolean useAddCall) {
        this.service = service;
        this.useAddCall = useAddCall;
        manager = service.getSystemService(TelecomManager.class);
        main = P.MAIN::post;
    }

    String name() {
        return useAddCall ? "addCall" : "ConnectionService";
    }

    private void log(String text) {
        P.log(service, "S7", name() + ": " + text);
    }

    void incoming(String caller) {
        try {
            if (useAddCall && Build.VERSION.SDK_INT >= 34) {
                addCall(caller);
            } else {
                PhoneAccountHandle handle = new PhoneAccountHandle(
                        new ComponentName(service, ProbeConnectionService.class), "connection");
                manager.registerPhoneAccount(PhoneAccount.builder(handle, "zalor probe")
                        .setCapabilities(PhoneAccount.CAPABILITY_SELF_MANAGED)
                        .addSupportedUriScheme(PhoneAccount.SCHEME_SIP)
                        .build());
                Bundle extras = new Bundle();
                extras.putParcelable(TelecomManager.EXTRA_INCOMING_CALL_ADDRESS, ADDRESS);
                extras.putParcelable(TelecomManager.EXTRA_PHONE_ACCOUNT_HANDLE, handle);
                connecting = this;
                manager.addNewIncomingCall(handle, extras);
                log("addNewIncomingCall sent");
            }
        } catch (RuntimeException e) {
            log("FAILED " + e);
            service.end("Telecom refused", false);
        }
    }

    @TargetApi(34)
    private void addCall(String caller) {
        // The component must not be the ConnectionService's own; that one only lends Telecom a
        // way to let the app open an activity.
        PhoneAccountHandle handle = new PhoneAccountHandle(
                new ComponentName(service.getPackageName(), "TransactionalAccount"),
                "transactional");
        manager.registerPhoneAccount(PhoneAccount.builder(handle, "zalor probe")
                .setCapabilities(PhoneAccount.CAPABILITY_SELF_MANAGED
                        | PhoneAccount.CAPABILITY_SUPPORTS_TRANSACTIONAL_OPERATIONS)
                .build());
        CallAttributes attributes = new CallAttributes.Builder(
                handle, CallAttributes.DIRECTION_INCOMING, caller, ADDRESS)
                .setCallType(CallAttributes.AUDIO_CALL)
                .setCallCapabilities(CallAttributes.SUPPORTS_SET_INACTIVE)
                .build();
        manager.addCall(attributes, main, new OutcomeReceiver<CallControl, CallException>() {
            @Override
            public void onResult(CallControl result) {
                control = result;
                log("call added");
                if (over) {
                    disconnect(true);
                } else {
                    service.added();
                }
            }

            @Override
            public void onError(CallException e) {
                log("addCall FAILED code " + e.getCode() + " " + e.getMessage());
                service.end("Telecom refused", false);
            }
        }, new CallControlCallback() {
            @Override
            public void onSetActive(Consumer<Boolean> done) {
                service.hold(false);
                done.accept(true);
            }

            @Override
            public void onSetInactive(Consumer<Boolean> done) {
                service.hold(true);
                done.accept(true);
            }

            @Override
            public void onAnswer(int type, Consumer<Boolean> done) {
                service.answer("Telecom (headset, car, watch)", false);
                done.accept(true);
            }

            @Override
            public void onDisconnect(DisconnectCause cause, Consumer<Boolean> done) {
                done.accept(true);
                service.end("Telecom: " + cause, false);
            }

            @Override
            public void onCallStreamingStarted(Consumer<Boolean> done) {
                done.accept(false);
            }
        }, new CallEventCallback() {
            @Override
            public void onCallEndpointChanged(CallEndpoint now) {
                endpoint = now;
                log("route is " + now.getEndpointName() + " (type " + now.getEndpointType() + ")");
            }

            @Override
            public void onAvailableCallEndpointsChanged(List<CallEndpoint> all) {
                setEndpoints(all);
            }

            @Override
            public void onMuteStateChanged(boolean muted) {
                log("muted=" + muted);
            }

            @Override
            public void onCallStreamingFailed(int reason) {}

            @Override
            public void onEvent(String event, Bundle extras) {
                log("event " + event);
            }
        });
    }

    @TargetApi(34)
    private void setEndpoints(List<CallEndpoint> all) {
        endpoints = new ArrayList<>(all);
        StringBuilder names = new StringBuilder();
        for (CallEndpoint e : all) {
            names.append(e.getEndpointName()).append("; ");
        }
        log("routes available: " + names);
    }

    @TargetApi(34)
    private OutcomeReceiver<Void, CallException> report(String what) {
        return new OutcomeReceiver<Void, CallException>() {
            @Override
            public void onResult(Void result) {
                log(what + " ok");
            }

            @Override
            public void onError(CallException e) {
                log(what + " FAILED code " + e.getCode() + " " + e.getMessage());
            }
        };
    }

    void answer() {
        if (control != null && Build.VERSION.SDK_INT >= 34) {
            ((CallControl) control).answer(CallAttributes.AUDIO_CALL, main, report("answer"));
        } else if (connection != null) {
            connection.setActive();
        }
    }

    void disconnect(boolean rejected) {
        over = true;
        DisconnectCause cause = new DisconnectCause(
                rejected ? DisconnectCause.REJECTED : DisconnectCause.LOCAL);
        if (control != null && Build.VERSION.SDK_INT >= 34) {
            ((CallControl) control).disconnect(cause, main, report("disconnect"));
            control = null;
        } else if (connection != null) {
            connection.setDisconnected(cause);
            connection.destroy();
            connection = null;
        }
    }

    @SuppressWarnings("deprecation") // setAudioRoute before Android 14
    void nextRoute() {
        if (control != null && Build.VERSION.SDK_INT >= 34) {
            if (endpoints.isEmpty()) {
                log("no routes reported");
                return;
            }
            int at = (endpoints.indexOf(endpoint) + 1) % endpoints.size();
            CallEndpoint to = (CallEndpoint) endpoints.get(at);
            ((CallControl) control).requestCallEndpointChange(to, main,
                    report("change route to " + to.getEndpointName()));
        } else if (connection != null) {
            CallAudioState state = connection.getCallAudioState();
            int[] routes = {CallAudioState.ROUTE_EARPIECE, CallAudioState.ROUTE_SPEAKER,
                    CallAudioState.ROUTE_WIRED_HEADSET, CallAudioState.ROUTE_BLUETOOTH};
            for (int i = 0; i < routes.length; i++) {
                int route = routes[nextRoute++ % routes.length];
                if (state != null && (state.getSupportedRouteMask() & route) != 0
                        && state.getRoute() != route) {
                    log("asking for route " + CallAudioState.audioRouteToString(route));
                    connection.setAudioRoute(route);
                    return;
                }
            }
            log("no other route");
        }
    }

    /** The ConnectionService's side. */
    Connection connection(String caller) {
        connection = new Connection() {
            @Override
            public void onShowIncomingCallUi() {
                log("onShowIncomingCallUi");
                service.added();
            }

            @Override
            public void onAnswer() {
                service.answer("Telecom (headset, car, watch)", false);
                setActive();
            }

            @Override
            public void onAnswer(int videoState) {
                onAnswer();
            }

            @Override
            public void onReject() {
                service.end("Telecom rejected it", true);
            }

            @Override
            public void onDisconnect() {
                service.end("Telecom disconnected it", true);
            }

            @Override
            public void onHold() {
                setOnHold();
                service.hold(true);
            }

            @Override
            public void onUnhold() {
                setActive();
                service.hold(false);
            }

            @Override
            public void onSilence() {
                log("onSilence");
            }

            @Override
            public void onCallAudioStateChanged(CallAudioState state) {
                log("audio state " + state);
            }
        };
        connection.setConnectionProperties(Connection.PROPERTY_SELF_MANAGED);
        connection.setConnectionCapabilities(
                Connection.CAPABILITY_HOLD | Connection.CAPABILITY_SUPPORT_HOLD);
        connection.setAudioModeIsVoip(true);
        connection.setVideoState(VideoProfile.STATE_AUDIO_ONLY);
        connection.setAddress(ADDRESS, TelecomManager.PRESENTATION_ALLOWED);
        connection.setCallerDisplayName(caller, TelecomManager.PRESENTATION_ALLOWED);
        connection.setRinging();
        return connection;
    }

    void refused() {
        log("onCreateIncomingConnectionFailed: the system refused the call");
        service.end("Telecom refused", false);
    }
}
