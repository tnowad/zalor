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
 * Picture in picture for a running call or a video: the app draws it into the small window, and
 * the window's buttons come back through {@link NotificationActionReceiver}. The Rust side says
 * what may float (apps/zalor-android/src/notify/calls.rs for a call, {@link VideoFloat} for a
 * video): nothing behind the app lock or of a hidden chat. There is one small window, and a
 * running call always has it: a video neither takes over a call's window nor closes it.
 */
final class Pip {
    static final String ACTION = "io.github.tnowad.zalor.CALL_BUTTON";
    static final String EXTRA_BUTTON = "button";
    private static final String VIDEO_ACTION = "io.github.tnowad.zalor.VIDEO_BUTTON";
    /** The video window's own "close", which the app carries out itself. */
    private static final int CLOSE_VIDEO = -1;
    /** Its request codes must not be a call's. */
    private static final int VIDEO_CODES = 100;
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
    private static boolean videoFloats;
    private static boolean videoAuto;
    private static boolean videoPlaying;
    private static int videoWidth;
    private static int videoHeight;
    private static Rect videoSource;

    private Pip() {}

    static native void nativePictureInPicture(boolean on);

    static native void nativeCallButton(int button);

    /** The activity whose window floats. */
    static synchronized void attach(Activity activity) {
        main = new WeakReference<>(activity);
        videoFloats = false;
        videoAuto = false;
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
        if ((call || videoFloats) && supported(activity) && !activity.isInPictureInPictureMode()) {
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

    /**
     * The video as it is now, on the UI thread. {@code floats}: it may be in the small window;
     * {@code auto}: it goes there when the user leaves. While a call runs it is only noted.
     */
    static synchronized void video(Activity activity, boolean floats, boolean auto,
            boolean playing, int width, int height, Rect source) {
        boolean was = videoFloats;
        videoFloats = floats;
        videoAuto = auto;
        videoPlaying = playing;
        videoWidth = width;
        videoHeight = height;
        videoSource = source;
        if (call || !supported(activity) || (!floats && !was)) {
            return;
        }
        activity.setPictureInPictureParams(params(activity));
        if (!floats && activity.isInPictureInPictureMode()) {
            // It must not show any more: close the window without opening the app.
            activity.moveTaskToBack(false);
        }
    }

    /** The player's button. */
    static synchronized void enterVideo(Activity activity) {
        if (!call && videoFloats && supported(activity)) {
            enter(activity);
        }
    }

    /** A button of the video's window. False if the intent is not one. */
    static boolean videoButton(Intent intent) {
        if (!VIDEO_ACTION.equals(intent.getAction())) {
            return false;
        }
        int button = intent.getIntExtra(EXTRA_BUTTON, CLOSE_VIDEO);
        if (button != CLOSE_VIDEO) {
            VideoFloat.button(button);
            return true;
        }
        synchronized (Pip.class) {
            Activity activity = main.get();
            // Stopping the window pauses the video.
            if (!call && activity != null && activity.isInPictureInPictureMode()) {
                activity.moveTaskToBack(false);
            }
        }
        return true;
    }

    private static void enter(Activity activity) {
        try {
            activity.enterPictureInPictureMode(params(activity));
        } catch (IllegalStateException e) {
            // Turned off for this app in the system's settings.
        }
    }

    /** The user is leaving the app. From Android 12 auto-enter does this. */
    static synchronized void leaving(Activity activity) {
        if (Build.VERSION.SDK_INT >= 31 || !(call || videoAuto) || !supported(activity)) {
            return;
        }
        enter(activity);
    }

    private static boolean supported(Context context) {
        return context.getPackageManager()
                .hasSystemFeature(PackageManager.FEATURE_PICTURE_IN_PICTURE);
    }

    private static synchronized PictureInPictureParams params(Activity activity) {
        if (!call && videoFloats) {
            return videoParams(activity);
        }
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

    private static PictureInPictureParams videoParams(Activity activity) {
        List<RemoteAction> actions = new ArrayList<>();
        RemoteAction back = videoAction(activity, VideoFloat.BACK,
                android.R.drawable.ic_media_rew, R.string.video_back);
        RemoteAction toggle = videoAction(activity, VideoFloat.PLAY_PAUSE,
                videoPlaying ? android.R.drawable.ic_media_pause
                        : android.R.drawable.ic_media_play,
                videoPlaying ? R.string.video_pause : R.string.video_play);
        RemoteAction forward = videoAction(activity, VideoFloat.FORWARD,
                android.R.drawable.ic_media_ff, R.string.video_forward);
        RemoteAction close = videoAction(activity, CLOSE_VIDEO,
                android.R.drawable.ic_menu_close_clear_cancel, R.string.video_close);
        int room = activity.getMaxNumPictureInPictureActions();
        if (room >= 3) {
            actions.add(back);
        }
        actions.add(toggle);
        if (room >= 2) {
            actions.add(forward);
        }
        // From Android 13 the window's own cross takes our close; before, where there is room.
        if (Build.VERSION.SDK_INT < 33 && room >= 4) {
            actions.add(close);
        }
        Rational shape = shape(videoWidth, videoHeight);
        PictureInPictureParams.Builder builder = new PictureInPictureParams.Builder()
                .setAspectRatio(shape)
                .setSourceRectHint(videoSource != null ? videoSource : source(activity, shape))
                .setActions(actions);
        if (Build.VERSION.SDK_INT >= 31) {
            builder.setAutoEnterEnabled(videoAuto);
            builder.setSeamlessResizeEnabled(true);
        }
        if (Build.VERSION.SDK_INT >= 33) {
            builder.setCloseAction(close);
        }
        return builder.build();
    }

    /** The picture's shape, held within what Android takes (1:2.39 to 2.39:1). */
    private static Rational shape(int width, int height) {
        if (width <= 0 || height <= 0) {
            return new Rational(16, 9);
        }
        if (width * 100L > height * 239L) {
            return new Rational(239, 100);
        }
        if (height * 100L > width * 239L) {
            return new Rational(100, 239);
        }
        return new Rational(width, height);
    }

    private static RemoteAction videoAction(Context context, int button, int icon, int label) {
        Intent intent = new Intent(context, NotificationActionReceiver.class)
                .setAction(VIDEO_ACTION)
                .putExtra(EXTRA_BUTTON, button);
        PendingIntent pending = PendingIntent.getBroadcast(context, VIDEO_CODES + button, intent,
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        String text = context.getString(label);
        return new RemoteAction(Icon.createWithResource(context, icon), text, text, pending);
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
