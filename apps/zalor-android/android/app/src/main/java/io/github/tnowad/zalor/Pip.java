package io.github.tnowad.zalor;

import android.app.Activity;
import android.app.PendingIntent;
import android.app.PictureInPictureParams;
import android.app.RemoteAction;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.graphics.Rect;
import android.graphics.drawable.Icon;
import android.os.Build;
import android.util.Rational;

import java.lang.ref.WeakReference;
import java.util.ArrayList;
import java.util.List;

/**
 * Picture in picture for a running call: the app draws the call into the small window, and the
 * window's buttons (mute, camera, hang up) come back through {@link NotificationActionReceiver}.
 * The Rust side (apps/zalor-android/src/notify/calls.rs) says when a call may float: not behind
 * the app lock and not for a hidden chat.
 */
final class Pip {
    static final String ACTION = "io.github.tnowad.zalor.CALL_BUTTON";
    static final String EXTRA_BUTTON = "button";
    /** The buttons, as zalor_ui::call_surface counts them. */
    static final int MUTE = 0;
    private static final int CAMERA = 1;
    static final int HANG_UP = 2;
    static final int SPEAKER = 3;

    private static WeakReference<Activity> main = new WeakReference<>(null);
    private static boolean call;
    private static boolean muted;
    private static boolean video;
    private static boolean cameraOn;

    private Pip() {}

    static native void nativePictureInPicture(boolean on);

    static native void nativeCallButton(int button);

    /** The activity whose window floats. */
    static synchronized void attach(Activity activity) {
        main = new WeakReference<>(activity);
        // The source rectangle follows the window: rotation, split screen, a fold.
        activity.getWindow().getDecorView().addOnLayoutChangeListener(
                (view, left, top, right, bottom, oldLeft, oldTop, oldRight, oldBottom) -> {
                    boolean moved = right - left != oldRight - oldLeft
                            || bottom - top != oldBottom - oldTop;
                    if (moved) {
                        resized(activity);
                    }
                });
    }

    private static synchronized void resized(Activity activity) {
        if (call && supported(activity) && !activity.isInPictureInPictureMode()) {
            activity.setPictureInPictureParams(params(activity));
        }
    }

    /**
     * The part of the window the small one grows out of: the middle of it, in its shape, so
     * that the move crops and does not stretch. Null before the window has a size.
     */
    private static Rect source(Activity activity, Rational shape) {
        Rect window = new Rect();
        if (!activity.getWindow().getDecorView().getGlobalVisibleRect(window)) {
            return null;
        }
        int width = window.width();
        int height = window.height();
        if (width * shape.getDenominator() > height * shape.getNumerator()) {
            width = height * shape.getNumerator() / shape.getDenominator();
        } else {
            height = width * shape.getDenominator() / shape.getNumerator();
        }
        int left = window.centerX() - width / 2;
        int top = window.centerY() - height / 2;
        return new Rect(left, top, left + width, top + height);
    }

    /** The call as it is now; {@code floating}: one runs and may float. */
    static synchronized void set(
            boolean floating, boolean isMuted, boolean isVideo, boolean isCameraOn) {
        boolean was = call;
        call = floating;
        muted = isMuted;
        video = isVideo;
        cameraOn = isCameraOn;
        Activity activity = main.get();
        if (activity == null || !supported(activity)) {
            return;
        }
        activity.runOnUiThread(() -> {
            if (activity.isDestroyed()) {
                return;
            }
            // Also outside the window: from Android 12 the system enters it by itself with what
            // was set last.
            if (floating || was) {
                activity.setPictureInPictureParams(params(activity));
            }
            if (!floating && was && activity.isInPictureInPictureMode()) {
                // The call is over, or must not show: close the window without opening the app.
                activity.moveTaskToBack(false);
            }
        });
    }

    /** The user is leaving the app. From Android 12 auto-enter does this. */
    static synchronized void leaving(Activity activity) {
        if (Build.VERSION.SDK_INT >= 31 || !call || !supported(activity)) {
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

    private static synchronized PictureInPictureParams params(Activity activity) {
        List<RemoteAction> actions = new ArrayList<>();
        actions.add(action(activity, MUTE,
                muted ? R.drawable.ic_call_mic_off : R.drawable.ic_call_mic,
                muted ? R.string.call_unmute : R.string.call_mute));
        // Hanging up matters more than the camera where the window takes fewer buttons.
        if (video && activity.getMaxNumPictureInPictureActions() >= 3) {
            actions.add(action(activity, CAMERA,
                    cameraOn ? R.drawable.ic_call_camera : R.drawable.ic_call_camera_off,
                    cameraOn ? R.string.call_camera_off : R.string.call_camera_on));
        }
        actions.add(action(activity, HANG_UP, R.drawable.ic_call_end, R.string.call_hang_up));
        Rational shape = video ? new Rational(3, 4) : new Rational(16, 9);
        PictureInPictureParams.Builder builder = new PictureInPictureParams.Builder()
                .setAspectRatio(shape)
                .setSourceRectHint(source(activity, shape))
                .setActions(actions);
        if (Build.VERSION.SDK_INT >= 31) {
            builder.setAutoEnterEnabled(call);
            // Seamless resizing suits a picture; the voice call's text would stretch.
            builder.setSeamlessResizeEnabled(video);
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
