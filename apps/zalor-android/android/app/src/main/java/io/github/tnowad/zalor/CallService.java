package io.github.tnowad.zalor;

import android.app.Notification;
import android.app.Service;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.os.Build;
import android.os.IBinder;

/**
 * Keeps the microphone and camera of a running call while the app is in the background. It does
 * no work: the audio and the connection are the Rust side's. {@link CallNotify} starts and stops it.
 */
public final class CallService extends Service {
    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        Notify notify = Notify.get();
        if (notify == null) {
            // A new process: the activity that held the connection is gone.
            Services.giveUp(this, CallNotify.ID_CALL_SERVICE);
            return START_NOT_STICKY;
        }
        // The system takes the call style only from a service in the foreground; a phone that
        // refuses it gets the plain notification.
        int types = CallNotify.callServiceTypes(this);
        boolean started = foreground(notify, types);
        // From the background a call the system knows may be refused the microphone and camera
        // types: it keeps the phone call type, and gets the others when a screen shows.
        if (!started && Build.VERSION.SDK_INT >= 29 && CallTelecom.routing()) {
            types = ServiceInfo.FOREGROUND_SERVICE_TYPE_PHONE_CALL;
            started = foreground(notify, types);
        }
        if (!started) {
            // The app left the foreground, or the permission was taken back, in the meantime.
            Services.giveUp(this, CallNotify.ID_CALL_SERVICE);
            return START_NOT_STICKY;
        }
        notify.calls.callServiceStarted(types);
        return START_NOT_STICKY;
    }

    private boolean foreground(Notify notify, int types) {
        return foreground(notify.calls.serviceNotification(true), types)
                || foreground(notify.calls.serviceNotification(false), types);
    }

    private boolean foreground(Notification notification, int types) {
        try {
            if (Build.VERSION.SDK_INT >= 30) {
                startForeground(CallNotify.ID_CALL_SERVICE, notification, types);
            } else {
                startForeground(CallNotify.ID_CALL_SERVICE, notification);
            }
            return true;
        } catch (RuntimeException e) {
            return false;
        }
    }

    @Override
    public void onDestroy() {
        Notify notify = Notify.get();
        if (notify != null) {
            notify.calls.callServiceStopped();
        }
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }
}
