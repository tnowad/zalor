package io.github.tnowad.zalor;

import android.Manifest;
import android.app.Activity;

/**
 * What the Rust side asks of the platform for audio and the camera
 * (apps/zalor-android/src/media). One object, made at start-up; the methods are called from Rust
 * threads.
 */
public final class MediaBridge {
    private static final int GRANTED = 0;
    private static final int ASKING = 1;
    private static final int DENIED = 2;

    private final Activity activity;

    public MediaBridge(Activity activity) {
        this.activity = activity;
    }

    /** Before a voice message is recorded: 0 granted, 1 asking now, 2 refused for good. */
    public int microphoneAccess() {
        if (Permissions.granted(activity, Manifest.permission.RECORD_AUDIO)) {
            return GRANTED;
        }
        if (Permissions.blocked(activity, Manifest.permission.RECORD_AUDIO)) {
            return DENIED;
        }
        Permissions.request(activity, Manifest.permission.RECORD_AUDIO, granted -> {});
        return ASKING;
    }
}
