package io.github.tnowad.zalor;

import android.app.Activity;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.SharedPreferences;
import android.graphics.Rect;
import android.media.AudioAttributes;
import android.media.AudioFocusRequest;
import android.media.AudioManager;
import android.os.Handler;
import android.os.Looper;

/**
 * The video player's part of the phone: audio focus while a video sounds, and what
 * {@link Pip} needs to float it. The Rust side (zalor_ui's video_viewer/float.rs) says what may
 * float. No media session: a voice message keeps the only one.
 */
final class VideoFloat {
    /** The buttons, as zalor_ui::VideoButton counts them. */
    static final int PLAY_PAUSE = 0;
    static final int BACK = 1;
    static final int FORWARD = 2;
    private static final int PAUSE = 3;

    private static final String PREFERENCES = "video";
    private static final String KEEP = "keep_playing";

    private final Activity activity;
    private final Handler main = new Handler(Looper.getMainLooper());
    private AudioFocusRequest focus;
    private boolean noisyRegistered;
    private boolean floats;
    private boolean playing;
    private int width;
    private int height;
    private Rect source;

    /** Headphones pulled out: the speaker does not take over. */
    private final BroadcastReceiver noisy = new BroadcastReceiver() {
        @Override
        public void onReceive(Context context, Intent intent) {
            button(PAUSE);
        }
    };

    VideoFloat(Activity activity) {
        this.activity = activity;
    }

    private static native void nativeButton(int button);

    private static native void nativeHidden();

    static void button(int button) {
        try {
            nativeButton(button);
        } catch (UnsatisfiedLinkError e) {
            // The library is not there to hear it.
        }
    }

    /** Called from Rust. {@code floats}: the video may go into the small window. */
    public void show(boolean sounding, boolean floats, boolean playing, int width, int height,
            int left, int top, int right, int bottom) {
        main.post(() -> {
            if (activity.isDestroyed()) {
                return;
            }
            sound(sounding);
            this.floats = floats;
            this.playing = playing;
            this.width = width;
            this.height = height;
            source = right > left && bottom > top ? new Rect(left, top, right, bottom) : null;
            apply();
        });
    }

    /** Called from Rust: the player's picture-in-picture button. */
    public void enter() {
        main.post(() -> {
            if (!activity.isDestroyed()) {
                Pip.enterVideo(activity);
            }
        });
    }

    /** Called from Rust. */
    public boolean keeps() {
        return preferences().getBoolean(KEEP, true);
    }

    /** Called from Rust. */
    public void setKeeps(boolean on) {
        preferences().edit().putBoolean(KEEP, on).apply();
        main.post(this::apply);
    }

    private SharedPreferences preferences() {
        return activity.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE);
    }

    private void apply() {
        Pip.video(activity, floats, floats && playing && keeps(), playing, width, height, source);
    }

    /** The window is out of sight: the small one was closed, or there was none. */
    void stopped() {
        try {
            nativeHidden();
        } catch (UnsatisfiedLinkError e) {
            // Nothing plays without the library.
        }
        sound(false);
    }

    void release() {
        sound(false);
    }

    private void sound(boolean on) {
        AudioManager audio = activity.getSystemService(AudioManager.class);
        if (on && focus == null) {
            focus = new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
                    .setAudioAttributes(new AudioAttributes.Builder()
                            .setUsage(AudioAttributes.USAGE_MEDIA)
                            .setContentType(AudioAttributes.CONTENT_TYPE_MOVIE)
                            .build())
                    .setOnAudioFocusChangeListener(change -> {
                        // Ducking is the system's doing; anything else takes the sound.
                        if (change == AudioManager.AUDIOFOCUS_LOSS
                                || change == AudioManager.AUDIOFOCUS_LOSS_TRANSIENT) {
                            button(PAUSE);
                        }
                    }, main)
                    .build();
            if (audio.requestAudioFocus(focus) != AudioManager.AUDIOFOCUS_REQUEST_GRANTED) {
                button(PAUSE);
            }
            activity.registerReceiver(noisy,
                    new IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY));
            noisyRegistered = true;
        } else if (!on && focus != null) {
            audio.abandonAudioFocusRequest(focus);
            focus = null;
            if (noisyRegistered) {
                activity.unregisterReceiver(noisy);
                noisyRegistered = false;
            }
        }
    }
}
