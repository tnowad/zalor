package io.github.tnowad.zalor;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.Service;
import android.content.pm.ServiceInfo;
import android.os.Build;

final class Services {
    /**
     * Ends a service that has nothing to hold. A start through startForegroundService must reach
     * startForeground even so, or Android ends the app: it goes to the foreground as a short
     * service, which needs no permission, and stops.
     */
    static void giveUp(Service service, int id) {
        NotificationManager manager = service.getSystemService(NotificationManager.class);
        // Notify.configure names it; creating it again would rename it.
        if (manager.getNotificationChannel(Notify.CHANNEL_SERVICE) == null) {
            manager.createNotificationChannel(new NotificationChannel(Notify.CHANNEL_SERVICE,
                    "zalor", NotificationManager.IMPORTANCE_LOW));
        }
        Notification notification = new Notification.Builder(service, Notify.CHANNEL_SERVICE)
                .setSmallIcon(R.drawable.ic_notify)
                .setContentTitle("zalor")
                .build();
        try {
            if (Build.VERSION.SDK_INT >= 34) {
                service.startForeground(id, notification,
                        ServiceInfo.FOREGROUND_SERVICE_TYPE_SHORT_SERVICE);
            } else {
                service.startForeground(id, notification);
            }
        } catch (RuntimeException e) {
            // Nothing else to try.
        }
        service.stopSelf();
    }

    private Services() {}
}
