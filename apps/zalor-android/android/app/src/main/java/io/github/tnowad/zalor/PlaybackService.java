package io.github.tnowad.zalor;

import android.app.Service;
import android.content.ComponentName;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.os.Build;
import android.os.IBinder;

/**
 * Keeps a voice message playing behind another app and with the screen off, under the
 * notification of {@link VoiceControls}, which starts and ends it. It is its own service, started
 * while the app is in front by the press that plays the message: from Android 17 audio needs a
 * foreground service started that way, and one that is never a short service.
 */
public final class PlaybackService extends Service {
    private static PlaybackService running;

    static void stop() {
        if (running != null) {
            running.stopForeground(STOP_FOREGROUND_REMOVE);
            running.stopSelf();
            running = null;
        }
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        VoiceControls controls = VoiceControls.background();
        String action = intent == null ? null : intent.getAction();
        if (action != null) {
            // A button. With nothing left to press on, a start from behind another app must not
            // go on to ask for the foreground: Android 12 refuses it.
            if (controls != null) {
                controls.press(action);
            } else {
                stopSelf();
            }
            return START_NOT_STICKY;
        }
        // A service started for the foreground has to get there, even to leave at once.
        VoiceControls words = controls != null ? controls : new VoiceControls(this);
        if (Build.VERSION.SDK_INT >= 29) {
            startForeground(VoiceControls.ID_PLAYBACK, words.notification(this),
                    ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK);
        } else {
            startForeground(VoiceControls.ID_PLAYBACK, words.notification(this));
        }
        running = this;
        if (controls == null) {
            stop();
        } else {
            controls.inForeground();
        }
        return START_NOT_STICKY;
    }

    @Override
    public void onTaskRemoved(Intent root) {
        ComponentName started = root == null ? null : root.getComponent();
        if (!TaskRules.mainWindow(started == null ? null : started.getClassName(),
                ZalorActivity.class.getName())) {
            return;
        }
        VoiceControls controls = VoiceControls.background();
        if (controls != null) {
            controls.end();
        }
        stop();
    }

    @Override
    public void onDestroy() {
        if (running == this) {
            running = null;
        }
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }
}
