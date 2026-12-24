package io.github.tnowad.zalor;

import android.app.Notification;
import android.app.Service;
import android.content.Intent;
import android.os.Build;
import android.os.IBinder;

/**
 * Keeps the microphone and camera of a running call while the app is in the background. It does
 * no work: the audio and the connection are the Rust side's. {@link Notify} starts and stops it.
 */
public final class CallService extends Service {
    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        Notify notify = Notify.get();
        if (notify == null) {
            // A new process: the activity that held the connection is gone.
            Services.giveUp(this, Notify.ID_CALL_SERVICE);
            return START_NOT_STICKY;
        }
        Notification notification = new Notification.Builder(this, Notify.CHANNEL_SERVICE)
                .setSmallIcon(R.drawable.ic_notify)
                .setContentTitle("zalor")
                .setContentText(getString(R.string.notify_in_call))
                .setCategory(Notification.CATEGORY_SERVICE)
                .setOngoing(true)
                .setContentIntent(notify.openIntent(null))
                .build();
        try {
            if (Build.VERSION.SDK_INT >= 30) {
                startForeground(Notify.ID_CALL_SERVICE, notification,
                        Notify.callServiceTypes(this));
            } else {
                startForeground(Notify.ID_CALL_SERVICE, notification);
            }
        } catch (RuntimeException e) {
            // The app left the foreground, or the permission was taken back, in the meantime.
            Services.giveUp(this, Notify.ID_CALL_SERVICE);
            return START_NOT_STICKY;
        }
        notify.callServiceStarted();
        return START_NOT_STICKY;
    }

    @Override
    public void onDestroy() {
        Notify notify = Notify.get();
        if (notify != null) {
            notify.callServiceStopped();
        }
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }
}
