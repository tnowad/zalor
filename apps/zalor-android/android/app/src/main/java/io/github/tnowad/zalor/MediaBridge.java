package io.github.tnowad.zalor;

import android.Manifest;
import android.app.Activity;
import android.content.ActivityNotFoundException;
import android.content.Context;
import android.content.Intent;
import android.net.Uri;
import android.provider.Settings;

import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;

/**
 * What the Rust side asks of the platform for audio and the camera
 * (apps/zalor-android/src/media). One object, made at start-up and kept for the life of the
 * process; the methods are called from Rust threads. A call goes on when the activity is
 * destroyed: its audio needs none, and the camera is shut until the next one.
 */
public final class MediaBridge {
    private static final int GRANTED = 0;
    private static final int ASKING = 1;
    private static final int DENIED = 2;

    /** The activity that shows; guarded by the class. */
    private static Activity shown;
    private static Activity bubble;
    private static MediaBridge made;

    private final Context context;
    /** Permissions asked for here whose answer is not in yet. */
    private final Set<String> asking = ConcurrentHashMap.newKeySet();

    /** The running call's audio; guarded by {@code this}, as is what follows. */
    private CallAudio call;
    private CameraFeed camera;
    /** Whether the running call has used the camera. */
    private boolean video;
    /** The camera that is to be open whenever there is an activity to hold it. */
    private boolean wanted;
    private long cameraSession;
    private boolean cameraFront;
    private int facings;

    public MediaBridge(Activity activity) {
        context = activity.getApplicationContext();
        synchronized (MediaBridge.class) {
            made = this;
        }
    }

    /** A new activity shows. Main thread. */
    static void attach(Activity activity) {
        MediaBridge bridge;
        synchronized (MediaBridge.class) {
            shown = activity;
            bridge = made;
        }
        if (bridge != null) {
            bridge.attached();
        }
    }

    /** {@code activity} is destroyed. Main thread. */
    static void detach(Activity activity) {
        MediaBridge bridge;
        synchronized (MediaBridge.class) {
            if (shown != activity) {
                return; // a newer one shows already
            }
            shown = null;
            bridge = made;
        }
        if (bridge != null) {
            bridge.detached();
        }
    }

    /** A bubble with the chat in it is on screen: it can show Android's questions. */
    static synchronized void inFront(Activity activity) {
        bubble = activity;
    }

    static synchronized void gone(Activity activity) {
        if (bubble == activity) {
            bubble = null;
        }
    }

    /** Where to ask: the bubble in front, else the app's window. */
    private static synchronized Activity shown() {
        return bubble != null ? bubble : shown;
    }

    private synchronized void attached() {
        if (call != null) {
            call.shown();
        }
        if (wanted && camera == null) {
            openCamera();
        }
    }

    private synchronized void detached() {
        if (camera != null) {
            camera.stop();
            camera = null;
        }
    }

    /** Before a voice message is recorded: 0 granted, 1 asking now, 2 refused for good. */
    public int microphoneAccess() {
        if (Permissions.granted(context, Manifest.permission.RECORD_AUDIO)) {
            return GRANTED;
        }
        Activity activity = shown();
        if (activity == null) {
            return DENIED;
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
        if (Permissions.granted(context, permission)) {
            return GRANTED;
        }
        if (!ask) {
            return asking.contains(permission) ? ASKING : DENIED;
        }
        Activity activity = shown();
        if (activity == null || Permissions.blocked(activity, permission)) {
            return DENIED;
        }
        asking.add(permission);
        Permissions.request(activity, permission, granted -> asking.remove(permission));
        return ASKING;
    }

    /** The system's page about this app, where permissions are changed. */
    public void openAppSettings() {
        Activity activity = shown();
        if (activity == null) {
            return;
        }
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
        call = new CallAudio(context, MediaBridge::shown, session, ask);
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
            camera = null;
        }
        wanted = true;
        cameraSession = session;
        cameraFront = front;
        openCamera();
        video = true;
        if (call != null) {
            call.setVideo();
        }
    }

    private void openCamera() {
        Activity activity = shown();
        if (activity != null) {
            camera = new CameraFeed(activity, cameraSession, cameraFront);
            camera.start();
        }
    }

    public synchronized void stopCamera(long session) {
        if (!wanted || cameraSession != session) {
            return;
        }
        wanted = false;
        if (camera != null) {
            camera.stop();
            camera = null;
        }
        // A call that ended before its audio started: the next one is not a video call.
        if (call == null) {
            video = false;
        }
    }

    public synchronized void flipCamera() {
        cameraFront = !cameraFront;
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
    public synchronized int cameraFacings() {
        Activity activity = shown();
        if (activity != null) {
            facings = CameraFeed.facings(activity);
        }
        return facings;
    }

    public synchronized boolean speakerOn() {
        return call != null && call.speakerOn();
    }

    public synchronized void setSpeaker(boolean on) {
        if (call != null) {
            call.setSpeaker(on);
        }
    }

    /** The route menu: the route in use and those there are (CallRoute.pack); 0: no audio. */
    public synchronized int audioRoutes() {
        return call == null ? 0 : call.routes();
    }

    public synchronized void pickAudioRoute(int route) {
        if (call != null) {
            call.pick(route);
        }
    }

    /** The one bridge, for the call screen; null before the first activity made it. */
    static synchronized MediaBridge made() {
        return made;
    }
}
