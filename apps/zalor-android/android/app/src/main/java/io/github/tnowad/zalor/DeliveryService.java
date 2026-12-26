package io.github.tnowad.zalor;

import android.app.Activity;
import android.app.Notification;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.os.Build;
import android.os.IBinder;

/**
 * Keeps the process, and with it the connection the Rust side holds, in the foreground class
 * while the app is in the background or swiped away. It does no work and takes no wake lock. It
 * does not start the Rust side, which only an activity does: hence START_NOT_STICKY.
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
        if (notify == null) {
            // A new process: the activity that held the connection is gone.
            Services.giveUp(this, Notify.ID_SERVICE);
            return START_NOT_STICKY;
        }
        Notification notification = new Notification.Builder(this, Notify.CHANNEL_SERVICE)
                .setSmallIcon(R.drawable.ic_notify)
                .setContentTitle("zalor")
                .setContentText(notify.serviceText)
                .setCategory(Notification.CATEGORY_SERVICE)
                .setOngoing(true)
                .setContentIntent(notify.openIntent(null))
                .addAction(new Notification.Action.Builder(null, nativeDisconnectLabel(),
                        PendingIntent.getService(this, 0,
                                new Intent(this, DeliveryService.class)
                                        .setAction(ACTION_DISCONNECT),
                                PendingIntent.FLAG_IMMUTABLE))
                        .build())
                .build();
        if (Build.VERSION.SDK_INT >= 34) {
            startForeground(Notify.ID_SERVICE, notification,
                    ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE);
        } else {
            startForeground(Notify.ID_SERVICE, notification);
        }
        notify.serviceStarted();
        return START_NOT_STICKY;
    }

    private void disconnect(Notify notify) {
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
