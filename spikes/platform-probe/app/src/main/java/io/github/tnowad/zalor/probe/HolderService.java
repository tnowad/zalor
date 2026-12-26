package io.github.tnowad.zalor.probe;

import android.app.Notification;
import android.app.Service;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.os.Build;
import android.os.IBinder;

public final class HolderService extends Service {
    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        P.channels(this);
        Notification n = new Notification.Builder(this, P.CH_QUIET)
                .setSmallIcon(R.drawable.ic_probe)
                .setContentTitle("Probe holder service")
                .build();
        if (Build.VERSION.SDK_INT >= 34) {
            startForeground(1, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE);
        } else {
            startForeground(1, n);
        }
        return START_NOT_STICKY;
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }
}
