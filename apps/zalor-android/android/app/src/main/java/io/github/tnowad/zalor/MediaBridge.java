package io.github.tnowad.zalor;

import android.Manifest;
import android.app.Activity;
import android.content.ActivityNotFoundException;
import android.content.Intent;
import android.net.Uri;
import android.provider.Settings;

import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;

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
    /** Permissions asked for here whose answer is not in yet. */
    private final Set<String> asking = ConcurrentHashMap.newKeySet();

    /** The running call's audio; guarded by {@code this}. */
    private CallAudio call;
    private CameraFeed camera;
    /** Whether the running call has used the camera. */
    private boolean video;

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

    /**
     * Whether the microphone ({@code device} 0) or the camera (1) may be used: 0 granted, 1 the
     * question is up, 2 refused. With {@code ask} the user is asked first when Android still
     * allows that; without it nothing is asked.
     */
    public int permissionAccess(int device, boolean ask) {
        String permission =
                device == 0 ? Manifest.permission.RECORD_AUDIO : Manifest.permission.CAMERA;
        if (Permissions.granted(activity, permission)) {
            return GRANTED;
        }
        if (!ask) {
            return asking.contains(permission) ? ASKING : DENIED;
        }
        if (Permissions.blocked(activity, permission)) {
            return DENIED;
        }
        asking.add(permission);
        Permissions.request(activity, permission, granted -> asking.remove(permission));
        return ASKING;
    }

    /** The system's page about this app, where permissions are changed. */
    public void openAppSettings() {
        Intent page = new Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                Uri.fromParts("package", activity.getPackageName(), null));
        activity.runOnUiThread(() -> {
            try {
                activity.startActivity(page);
            } catch (ActivityNotFoundException e) {
                // No such page on this phone.
            }
        });
    }

    /**
     * Opens the call's audio. {@code session} names it in what comes back to Rust. Without
     * {@code ask} the microphone is not asked for: it was refused in this call.
     */
    public synchronized void startCall(long session, boolean ask) {
        if (call != null) {
            call.stop();
        }
        call = new CallAudio(activity, session, ask);
        call.start();
        if (video) {
            call.setVideo();
        }
    }

    /** Closes the audio of {@code session} and puts the phone's audio back as it was. */
    public synchronized void stopCall(long session) {
        if (call != null && call.session == session) {
            call.stop();
            call = null;
            video = false;
        }
    }

    /** Opens a camera. {@code session} names it in what comes back to Rust. */
    public synchronized void startCamera(long session, boolean front) {
        if (camera != null) {
            camera.stop();
        }
        camera = new CameraFeed(activity, session, front);
        camera.start();
        video = true;
        if (call != null) {
            call.setVideo();
        }
    }

    public synchronized void stopCamera(long session) {
        if (camera != null && camera.session == session) {
            camera.stop();
            camera = null;
            // A call that ended before its audio started: the next one is not a video call.
            if (call == null) {
                video = false;
            }
        }
    }

    public synchronized void flipCamera() {
        if (camera != null) {
            camera.flip();
        }
    }

    /** Whether the open camera has a light. */
    public synchronized boolean hasTorch() {
        return camera != null && camera.hasTorch();
    }

    public synchronized void setTorch(boolean on) {
        if (camera != null) {
            camera.torch(on);
        }
    }

    /** Which cameras there are: 1 front, 2 back, 3 both. */
    public int cameraFacings() {
        return CameraFeed.facings(activity);
    }

    public synchronized boolean speakerOn() {
        return call != null && call.speakerOn();
    }

    public synchronized void setSpeaker(boolean on) {
        if (call != null) {
            call.setSpeaker(on);
        }
    }
}
