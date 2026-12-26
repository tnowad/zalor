package io.github.tnowad.zalor;

import android.app.Activity;
import android.app.PendingIntent;
import android.app.PictureInPictureParams;
import android.app.RemoteAction;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.graphics.drawable.Icon;
import android.os.Build;
import android.util.Rational;

import java.util.ArrayList;
import java.util.List;

/**
 * Picture in picture for a running call: the app draws the call into the small window, and the
 * window's buttons (mute, camera, hang up) come back through {@link NotificationActionReceiver}.
 * The Rust side (apps/zalor-android/src/notify/calls.rs) says when there is a call.
 */
final class CallPip {
    static final String ACTION = "io.github.tnowad.zalor.CALL_BUTTON";
    static final String EXTRA_BUTTON = "button";
    /** The buttons, as notify/calls.rs counts them. */
    private static final int MUTE = 0;
    private static final int CAMERA = 1;
    private static final int HANG_UP = 2;

    private static boolean call;
    private static boolean muted;
    private static boolean video;
    private static boolean cameraOn;

    private CallPip() {}

    static native void nativePictureInPicture(boolean on);

    static native void nativeCallButton(int button);

    /** The call as it is now. */
    static synchronized void set(
            Activity activity, boolean running, boolean isMuted, boolean isVideo,
            boolean isCameraOn) {
        call = running;
        muted = isMuted;
        video = isVideo;
        cameraOn = isCameraOn;
        if (activity == null || !supported(activity)) {
            return;
        }
        activity.runOnUiThread(() -> {
            if (!activity.isInPictureInPictureMode()) {
                return;
            }
            if (running) {
                activity.setPictureInPictureParams(params(activity));
            } else {
                // The call is over: close the window without opening the app.
                activity.moveTaskToBack(false);
            }
        });
    }

    static synchronized void enter(Activity activity) {
        if (!call || !supported(activity)) {
            return;
        }
        try {
            activity.enterPictureInPictureMode(params(activity));
        } catch (IllegalStateException e) {
            // Turned off for this app in the system's settings.
        }
    }

    private static boolean supported(Context context) {
        return context.getPackageManager()
                .hasSystemFeature(PackageManager.FEATURE_PICTURE_IN_PICTURE);
    }

    private static synchronized PictureInPictureParams params(Context context) {
        List<RemoteAction> actions = new ArrayList<>();
        actions.add(action(context, MUTE,
                muted ? R.drawable.ic_call_mic_off : R.drawable.ic_call_mic,
                muted ? R.string.call_unmute : R.string.call_mute));
        if (video) {
            actions.add(action(context, CAMERA,
                    cameraOn ? R.drawable.ic_call_camera : R.drawable.ic_call_camera_off,
                    cameraOn ? R.string.call_camera_off : R.string.call_camera_on));
        }
        actions.add(action(context, HANG_UP, R.drawable.ic_call_end, R.string.call_hang_up));
        PictureInPictureParams.Builder builder = new PictureInPictureParams.Builder()
                .setAspectRatio(video ? new Rational(3, 4) : new Rational(16, 9))
                .setActions(actions);
        if (Build.VERSION.SDK_INT >= 31) {
            builder.setSeamlessResizeEnabled(false);
        }
        return builder.build();
    }

    private static RemoteAction action(Context context, int button, int icon, int label) {
        Intent intent = new Intent(context, NotificationActionReceiver.class)
                .setAction(ACTION)
                .putExtra(EXTRA_BUTTON, button);
        PendingIntent pending = PendingIntent.getBroadcast(context, button, intent,
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        String text = context.getString(label);
        return new RemoteAction(Icon.createWithResource(context, icon), text, text, pending);
    }
}
