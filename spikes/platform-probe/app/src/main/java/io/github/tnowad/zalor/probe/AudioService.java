package io.github.tnowad.zalor.probe;

import android.app.Notification;
import android.app.Service;
import android.content.Intent;
import android.os.Build;
import android.os.IBinder;

/** The foreground service of one S5 test; gone again when the test ends. */
public final class AudioService extends Service {
    static final String RECORD = "record";
    static final String PATH = "path";
    static final String TYPE = "type";

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        boolean record = intent.getBooleanExtra(RECORD, false);
        String path = intent.getStringExtra(PATH);
        P.channels(this);
        Notification n = new Notification.Builder(this, P.CH_QUIET)
                .setSmallIcon(R.drawable.ic_probe)
                .setContentTitle("Probe audio test")
                .build();
        try {
            if (Build.VERSION.SDK_INT >= 29) {
                startForeground(2, n, intent.getIntExtra(TYPE, 0));
            } else {
                startForeground(2, n);
            }
        } catch (RuntimeException e) {
            P.log(this, "S5", path + ": startForeground REFUSED " + e);
            stopSelf();
            return START_NOT_STICKY;
        }
        P.log(this, "S5", path + ": foreground service accepted");
        Audio.run(getApplicationContext(), path, record, () -> stopSelf());
        return START_NOT_STICKY;
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }
}
