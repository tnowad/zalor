package io.github.tnowad.zalor;

import android.app.Activity;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.os.Build;
import android.os.IBinder;
import android.util.Log;

/**
 * Keeps the process, and with it the connection the Rust side holds, in the foreground class
 * while the app is in the background or swiped away. It does no work and takes no wake lock.
 * It is sticky: started again in a new process, or asked to by {@link HeadlessStart}, it starts
 * the Rust side without an activity, or stops if that is not wanted.
 */
public final class DeliveryService extends Service {
    private static final String ACTION_DISCONNECT = "io.github.tnowad.zalor.DISCONNECT";

    /** apps/zalor-android/src/runtime.rs: ends the process. */
    private static native void nativeDisconnect();

    private static native String nativeDisconnectLabel();

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        Notify notify = Notify.get();
        if (intent != null && ACTION_DISCONNECT.equals(intent.getAction())) {
            disconnect(notify);
            return START_NOT_STICKY;
        }
        // No intent: Android started the service again in a process of its own.
        int cause = intent == null
                ? HeadlessStart.RESTART
                : intent.getIntExtra(HeadlessStart.EXTRA_CAUSE, HeadlessStart.NONE);
        if (cause == HeadlessStart.NONE && notify != null) {
            if (!foreground(notify)) {
                return START_NOT_STICKY;
            }
            notify.serviceStarted();
            return START_STICKY;
        }
        // Within the seconds Android allows, before anything else is done.
        if (!foreground(notify)) {
            HeadlessStart.refused();
            // A restart Android would not let into the foreground: say so, do not go quiet.
            if (intent == null && HeadlessStart.may(this, HeadlessStart.RESTART)) {
                StoppedNotice.notReceiving(this);
            }
            return START_NOT_STICKY;
        }
        boolean goes = HeadlessStart.begin(this, cause == HeadlessStart.NONE
                ? HeadlessStart.RESTART : cause, started -> {
            Notify running = Notify.get();
            if (!started) {
                stop();
            } else if (running != null && foreground(running)) {
                running.serviceStarted();
            }
        });
        if (!goes) {
            stop();
            return START_NOT_STICKY;
        }
        return START_STICKY;
    }

    private void stop() {
        stopForeground(STOP_FOREGROUND_REMOVE);
        stopSelf();
    }

    /** Null, or not yet configured: a process just started, with no words from Rust yet. */
    private boolean foreground(Notify notify) {
        NotificationManager manager = getSystemService(NotificationManager.class);
        // Notify.configure names it; creating it again would rename it.
        if (manager.getNotificationChannel(Notify.CHANNEL_SERVICE) == null) {
            manager.createNotificationChannel(new NotificationChannel(Notify.CHANNEL_SERVICE,
                    "zalor", NotificationManager.IMPORTANCE_LOW));
        }
        Notification.Builder notification = new Notification.Builder(this, Notify.CHANNEL_SERVICE)
                .setSmallIcon(R.drawable.ic_notify)
                .setContentTitle("zalor")
                .setCategory(Notification.CATEGORY_SERVICE)
                .setOngoing(true);
        if (notify != null && !notify.serviceText.isEmpty()) {
            notification.setContentText(notify.serviceText)
                    .setContentIntent(notify.openIntent(null))
                    .addAction(new Notification.Action.Builder(null, nativeDisconnectLabel(),
                            PendingIntent.getService(this, 0,
                                    new Intent(this, DeliveryService.class)
                                            .setAction(ACTION_DISCONNECT),
                                    PendingIntent.FLAG_IMMUTABLE))
                            .build());
        }
        try {
            if (Build.VERSION.SDK_INT >= 34) {
                startForeground(Notify.ID_SERVICE, notification.build(),
                        ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE);
            } else {
                startForeground(Notify.ID_SERVICE, notification.build());
            }
            return true;
        } catch (RuntimeException e) {
            // Android 12 and later may refuse a restarted service the foreground.
            Log.w("zalor", "no foreground service: " + e.getClass().getSimpleName());
            stopSelf();
            return false;
        }
    }

    private void disconnect(Notify notify) {
        // First, so that nothing starts zalor again, whatever becomes of the rest.
        HeadlessStart.nativeDisconnected(getFilesDir().getAbsolutePath());
        stopForeground(STOP_FOREGROUND_REMOVE);
        stopSelf();
        ChatHeads.removeAll();
        if (notify == null) {
            return; // a new process: nothing is connected
        }
        Activity activity = notify.activity();
        if (activity != null) {
            // First, so that the system does not start it again when the process goes.
            activity.finishAndRemoveTask();
        }
        nativeDisconnect();
    }

    @Override
    public void onDestroy() {
        Notify notify = Notify.get();
        if (notify != null) {
            notify.serviceStopped();
        }
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }
}
