package io.github.tnowad.zalor;

import android.Manifest;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.content.pm.ServiceInfo;
import android.media.AudioAttributes;
import android.media.RingtoneManager;
import android.net.Uri;

/**
 * The notifications of calls and the service of a running call; {@link Notify} holds the one
 * instance. Rust (src/notify/calls.rs) calls in from its own threads. The service's state is
 * guarded by the {@code Notify} monitor, which also guards whether the app is in front.
 */
public final class CallNotify {
    static final String ACTION_DECLINE = "decline";
    static final String EXTRA_CALL = "io.github.tnowad.zalor.call";
    static final String EXTRA_ANSWER = "io.github.tnowad.zalor.answer";
    static final String CHANNEL_CALLS = "calls";
    private static final int ID_CALL = 3;
    static final int ID_CALL_SERVICE = 5;
    private static final long RING_MS = 60_000;

    private final Notify notify;
    private final Context context;
    private final NotificationManager manager;
    private boolean callWanted;
    private boolean callRunning;
    private boolean callForeground;
    /** The service types the running call service was started for. */
    private int callTypes;

    // Set by configure(), in the app's language.
    private String declineLabel;
    private String acceptLabel;
    String inCallText;

    private static native void nativeAttach(CallNotify calls);
    static native void nativeAnswer(int callId);
    static native void nativeDecline(int callId);

    CallNotify(Notify notify, Context context, NotificationManager manager) {
        this.notify = notify;
        this.context = context;
        this.manager = manager;
        // Until configure() gives them in the app's language.
        declineLabel = context.getString(R.string.notify_decline);
        acceptLabel = context.getString(R.string.notify_accept);
        inCallText = context.getString(R.string.notify_in_call);
    }

    /** Gives Rust the object it calls. */
    void attach() {
        nativeAttach(this);
    }

    /** labels: Notify.configure's. */
    void configure(String[] labels) {
        declineLabel = labels[11];
        acceptLabel = labels[12];
        inCallText = labels[13];
        NotificationChannel calls = new NotificationChannel(
                CHANNEL_CALLS, labels[2], NotificationManager.IMPORTANCE_HIGH);
        Uri ring = RingtoneManager.getDefaultUri(RingtoneManager.TYPE_RINGTONE);
        calls.setSound(ring, new AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_NOTIFICATION_RINGTONE)
                .build());
        calls.enableVibration(true);
        manager.createNotificationChannel(calls);
    }

    /** A call button of a notification or of picture in picture. False if it is not one. */
    static boolean received(Notify notify, Intent intent) {
        String action = intent.getAction();
        if (CallPip.ACTION.equals(action)) {
            CallPip.nativeCallButton(intent.getIntExtra(CallPip.EXTRA_BUTTON, -1));
            return true;
        }
        if (ACTION_DECLINE.equals(action)) {
            nativeDecline(intent.getIntExtra(EXTRA_CALL, 0));
            notify.calls.callOver("", "");
            return true;
        }
        return false;
    }

    // ---- called from Rust -----------------------------------------------------------------------

    public void call(int id, String title, String text, boolean silent) {
        Notification.Builder builder = notify.base(silent ? Notify.CHANNEL_QUIET : CHANNEL_CALLS)
                .setContentTitle(title)
                .setContentText(text)
                .setCategory(Notification.CATEGORY_CALL)
                .setOngoing(true)
                .setTimeoutAfter(RING_MS)
                .setContentIntent(notify.openIntent(null));
        Intent decline = new Intent(context, NotificationActionReceiver.class)
                .setAction(ACTION_DECLINE)
                .putExtra(EXTRA_CALL, id);
        builder.addAction(new Notification.Action.Builder(null,
                declineLabel,
                PendingIntent.getBroadcast(context, id, decline,
                        PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT))
                .build());
        // Opens the app, which answers once it is in front: the microphone is only given there.
        Intent accept = new Intent(context, ZalorActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_SINGLE_TOP)
                .setData(Uri.fromParts("zalor-call", Integer.toString(id), null))
                .putExtra(EXTRA_ANSWER, id)
                .putExtra(Notify.EXTRA_TOKEN, Notify.token(notify.preferences()));
        builder.addAction(new Notification.Action.Builder(null,
                acceptLabel,
                PendingIntent.getActivity(context, id, accept,
                        PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT))
                .build());
        Notification notification = builder.build();
        if (!silent) {
            // Rings until cancelled or timed out.
            notification.flags |= Notification.FLAG_INSISTENT;
        }
        manager.notify(ID_CALL, notification);
    }

    /** The call stopped ringing; missed is the line to leave behind, or empty. */
    public void callOver(String title, String missed) {
        manager.cancel(ID_CALL);
        if (!missed.isEmpty()) {
            manager.notify("missed", ID_CALL, notify.base(Notify.CHANNEL_QUIET)
                    .setContentTitle(title)
                    .setContentText(missed)
                    .setCategory(Notification.CATEGORY_MISSED_CALL)
                    .setAutoCancel(true)
                    .setContentIntent(notify.openIntent(null))
                    .build());
        }
    }

    /** The running call, for the picture-in-picture window and its buttons. */
    public void callState(boolean running, boolean muted, boolean video, boolean cameraOn) {
        CallPip.set(notify.activity(), running, muted, video, cameraOn);
    }

    public void callService(boolean wanted) {
        synchronized (notify) {
            callWanted = wanted;
            syncCallService();
        }
    }

    /** The foreground service types a call may use: those whose permission is held. */
    static int callServiceTypes(Context context) {
        int types = 0;
        if (context.checkSelfPermission(Manifest.permission.RECORD_AUDIO)
                == PackageManager.PERMISSION_GRANTED) {
            types |= ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE;
        }
        if (context.checkSelfPermission(Manifest.permission.CAMERA)
                == PackageManager.PERMISSION_GRANTED) {
            types |= ServiceInfo.FOREGROUND_SERVICE_TYPE_CAMERA;
        }
        return types;
    }

    void syncCallService() {
        synchronized (notify) {
            Intent intent = new Intent(context, CallService.class);
            int types = callWanted ? callServiceTypes(context) : 0;
            if (types != 0 && notify.resumed() && !notify.serviceText.isEmpty()
                    && (!callRunning || types != callTypes)) {
                // Android 14 gives these types only to an app in the foreground. A permission
                // granted mid-call restarts it with the new type, when its dialog closes.
                context.startForegroundService(intent);
                callRunning = true;
                callTypes = types;
            } else if (!callWanted && callRunning && callForeground) {
                context.stopService(intent);
                callRunning = false;
                callForeground = false;
            }
        }
    }

    void callServiceStarted() {
        synchronized (notify) {
            callRunning = true;
            callForeground = true;
            syncCallService();
        }
    }

    void callServiceStopped() {
        synchronized (notify) {
            callRunning = false;
            callForeground = false;
        }
    }
}
