package io.github.tnowad.zalor.probe;

import android.app.Activity;
import android.content.Intent;
import android.content.pm.ServiceInfo;

/** Invisible: exists only so that the foreground service is started while an activity is up. */
public final class TrampolineActivity extends Activity {
    private boolean done;

    @Override
    protected void onResume() {
        super.onResume();
        if (done) {
            return;
        }
        done = true;
        boolean record = getIntent().getBooleanExtra(AudioService.RECORD, false);
        try {
            startForegroundService(new Intent(this, AudioService.class)
                    .putExtra(AudioService.RECORD, record)
                    .putExtra(AudioService.PATH, "via-activity")
                    .putExtra(AudioService.TYPE, record
                            ? ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE
                            : ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK));
        } catch (RuntimeException e) {
            P.log(this, "S5", "via-activity: FAILED to start the service: " + e);
        }
        // Give the service time to reach the foreground before the activity goes.
        P.MAIN.postDelayed(this::finish, 500);
    }
}
