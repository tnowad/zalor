package io.github.tnowad.zalor;

import android.app.Notification;
import android.app.Service;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.os.Build;
import android.os.IBinder;

/**
 * Keeps the process, and with it the connection the Rust side holds, in the foreground class
 * while the app is in the background. It does no work and takes no wake lock. It cannot outlive
 * the activity, which owns the connection: hence START_NOT_STICKY.
 */
public final class DeliveryService extends Service {
    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        Notify notify = Notify.get();
        if (notify == null) {
            // A new process: the activity that held the connection is gone.
            SpikeLog.add(this, "delivery service started in a process with no runtime");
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
                .build();
        if (Build.VERSION.SDK_INT >= 34) {
            startForeground(Notify.ID_SERVICE, notification,
                    ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE);
        } else {
            startForeground(Notify.ID_SERVICE, notification);
        }
        notify.serviceStarted();
        SpikeLog.add(this, "delivery service in the foreground");
        return START_NOT_STICKY;
    }

    @Override
    public void onDestroy() {
        SpikeLog.add(this, "delivery service destroyed");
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
