package io.github.tnowad.zalor.probe;

import android.annotation.SuppressLint;
import android.app.Notification;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Person;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.os.Build;
import android.os.IBinder;

/**
 * One fake call. Starts as a waiting service (zalor's delivery service), rings from the
 * background, and holds the call: notification, Telecom side ({@link Telecom}) and audio
 * ({@link CallAudioLoop}).
 */
public final class CallService extends Service {
    static final String WAIT = "wait";
    static final String ANSWER = "answer";
    static final String HANGUP = "hangup";
    static final String ROUTE = "route";
    static final String ADD_CALL = "addCall";
    static final String FROM = "from";
    private static final int ID = 3;
    private static final String CALLER = "Test Caller";

    static CallService running;

    private Telecom telecom;
    private final CallAudioLoop audio = new CallAudioLoop();
    private boolean ringing;
    private boolean answered;
    private boolean held;
    private final Runnable start = this::startRinging;
    private final Runnable missed = () -> end("nobody answered for 60 s", true);

    static void command(Context c, String action, String from) {
        CallService call = running;
        if (call == null) {
            P.log(c, "S7", action + " from " + from + ": there is no call");
        } else if (ANSWER.equals(action)) {
            call.answer(from, true);
        } else if (HANGUP.equals(action)) {
            call.end(from, true);
        } else if (ROUTE.equals(action) && call.telecom != null) {
            call.telecom.nextRoute();
        }
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        if (intent == null || !WAIT.equals(intent.getAction())) {
            return START_NOT_STICKY;
        }
        if (running != null) {
            P.log(this, "S7", "a test call already exists");
            return START_NOT_STICKY;
        }
        running = this;
        P.channels(this);
        telecom = new Telecom(this, intent.getBooleanExtra(ADD_CALL, false));
        foreground(waiting(), Build.VERSION.SDK_INT >= 34
                ? ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE : 0, "waiting");
        P.log(this, "S7", telecom.name() + ": will ring in 8 s");
        P.MAIN.postDelayed(start, 8000);
        return START_NOT_STICKY;
    }

    private Notification waiting() {
        return new Notification.Builder(this, P.CH_QUIET)
                .setSmallIcon(R.drawable.ic_probe)
                .setContentTitle("Probe: waiting to ring")
                .build();
    }

    private void startRinging() {
        P.log(this, "S7", "ringing now " + P.state(this));
        ringing = true;
        telecom.incoming(CALLER);
    }

    /** Telecom accepted the call: show it. */
    void added() {
        if (!ringing) {
            return;
        }
        // ongoing-style foreground service without the microphone: allowed from the background.
        foreground(notification(), Build.VERSION.SDK_INT >= 29
                ? ServiceInfo.FOREGROUND_SERVICE_TYPE_PHONE_CALL : 0, "phoneCall");
        getSystemService(NotificationManager.class).notify(ID, notification());
        P.MAIN.postDelayed(missed, 60_000);
    }

    /** tellTelecom false: Telecom is the one asking. */
    void answer(String from, boolean tellTelecom) {
        P.log(this, "S7", "answer from " + from + " " + P.state(this));
        if (!ringing) {
            return;
        }
        ringing = false;
        answered = true;
        P.MAIN.removeCallbacks(missed);
        if (tellTelecom) {
            telecom.answer();
        }
        if (Build.VERSION.SDK_INT >= 30) {
            foreground(notification(), ServiceInfo.FOREGROUND_SERVICE_TYPE_PHONE_CALL
                    | ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE, "phoneCall|microphone");
        } else {
            foreground(notification(), Build.VERSION.SDK_INT >= 29
                    ? ServiceInfo.FOREGROUND_SERVICE_TYPE_PHONE_CALL : 0, "phoneCall");
        }
        getSystemService(NotificationManager.class).notify(ID, notification());
        IncomingCallActivity.close();
        audio.start(getApplicationContext());
    }

    /** Telecom holds or resumes the call (a cellular call, for one). */
    void hold(boolean on) {
        P.log(this, "S7", on ? "HELD by the system" : "resumed");
        held = on;
        audio.hold(on);
    }

    void end(String why, boolean tellTelecom) {
        if (running != this) {
            return;
        }
        P.log(this, "S7", "call over: " + why + (held ? " (while held)" : ""));
        running = null;
        P.MAIN.removeCallbacks(start);
        P.MAIN.removeCallbacks(missed);
        audio.stop();
        if (tellTelecom) {
            telecom.disconnect(ringing);
        }
        ringing = false;
        IncomingCallActivity.close();
        stopForeground(STOP_FOREGROUND_REMOVE);
        getSystemService(NotificationManager.class).cancel(ID);
        stopSelf();
    }

    @SuppressLint("WrongConstant")
    private void foreground(Notification n, int type, String name) {
        try {
            if (Build.VERSION.SDK_INT >= 29) {
                startForeground(ID, n, type);
            } else {
                startForeground(ID, n);
            }
            P.log(this, "S7", "foreground service type " + name + " accepted");
        } catch (RuntimeException e) {
            P.log(this, "S7", "foreground service type " + name + " REFUSED " + e);
        }
    }

    private Notification notification() {
        Intent screen = new Intent(this, IncomingCallActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        PendingIntent open = PendingIntent.getActivity(this, 1, screen,
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        // Answering goes through an activity, as zalor's Accept does: the microphone needs it.
        PendingIntent answer = PendingIntent.getActivity(this, 2,
                new Intent(screen).putExtra(ANSWER, true),
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        PendingIntent hangUp = PendingIntent.getBroadcast(this, 3,
                new Intent(this, ActionReceiver.class).setAction(HANGUP)
                        .putExtra(FROM, "notification"),
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        Notification.Builder b = new Notification.Builder(this, answered ? P.CH_QUIET : P.CH_CALL)
                .setSmallIcon(R.drawable.ic_probe)
                .setContentTitle(CALLER)
                .setContentText(answered ? "Test call, connected" : "Test call, incoming")
                .setCategory(Notification.CATEGORY_CALL)
                .setOngoing(true)
                .setContentIntent(open);
        if (!answered) {
            b.setFullScreenIntent(open, true);
        }
        if (Build.VERSION.SDK_INT >= 31) {
            Person caller = new Person.Builder().setName(CALLER).setImportant(true).build();
            b.setStyle(answered ? Notification.CallStyle.forOngoingCall(caller, hangUp)
                    : Notification.CallStyle.forIncomingCall(caller, hangUp, answer));
        } else {
            if (!answered) {
                b.addAction(new Notification.Action.Builder(null, "Answer", answer).build());
            }
            b.addAction(new Notification.Action.Builder(null, "Hang up", hangUp).build());
        }
        Notification n = b.build();
        if (!answered) {
            n.flags |= Notification.FLAG_INSISTENT;
        }
        return n;
    }

    @Override
    public void onDestroy() {
        if (running == this) {
            end("service destroyed", true);
        }
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }
}
