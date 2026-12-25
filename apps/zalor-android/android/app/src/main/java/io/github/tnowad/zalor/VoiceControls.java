package io.github.tnowad.zalor;

import android.content.Context;
import android.media.MediaMetadata;
import android.media.session.MediaSession;
import android.media.session.PlaybackState;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;

/**
 * A playing voice message as a media session, for the buttons of a headset or a car and the
 * system's media controls (apps/zalor-android/src/voice_controls.rs). It names no chat and no
 * sender: the system shows it outside the app.
 *
 * It lasts only while the activity is visible: the player lives in the frames the UI draws, and
 * none are drawn behind another app, where a press could not be carried out.
 */
final class VoiceControls {
    // As in voice_controls.rs.
    private static final int PLAY = 0;
    private static final int PAUSE = 1;
    private static final int STOP = 2;
    private static final int SEEK = 3;

    private static native void nativeControl(int control, long position);

    private final Context context;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final MediaClock clock = new MediaClock();
    private MediaSession session;
    private boolean visible;

    VoiceControls(Context context) {
        this.context = context;
    }

    /** UI thread. */
    void visible(boolean now) {
        visible = now;
        if (!now) {
            release();
        }
    }

    /** Any thread. A length of 0 says that nothing plays. */
    void update(String title, long id, long length, long position, boolean playing) {
        main.post(() -> {
            if (!visible || length <= 0) {
                release();
                return;
            }
            if (session == null) {
                start();
            }
            if (!clock.news(id, length, position, playing, SystemClock.elapsedRealtime())) {
                return;
            }
            session.setMetadata(new MediaMetadata.Builder()
                    .putString(MediaMetadata.METADATA_KEY_TITLE, title)
                    .putString(MediaMetadata.METADATA_KEY_ARTIST, "zalor")
                    .putLong(MediaMetadata.METADATA_KEY_DURATION, length)
                    .build());
            session.setPlaybackState(new PlaybackState.Builder()
                    .setActions(PlaybackState.ACTION_PLAY | PlaybackState.ACTION_PAUSE
                            | PlaybackState.ACTION_PLAY_PAUSE | PlaybackState.ACTION_STOP
                            | PlaybackState.ACTION_SEEK_TO)
                    .setState(playing ? PlaybackState.STATE_PLAYING : PlaybackState.STATE_PAUSED,
                            position, playing ? 1f : 0f)
                    .build());
        });
    }

    private void start() {
        session = new MediaSession(context, "zalor voice");
        session.setCallback(new MediaSession.Callback() {
            @Override
            public void onPlay() {
                nativeControl(PLAY, 0);
            }

            @Override
            public void onPause() {
                nativeControl(PAUSE, 0);
            }

            @Override
            public void onStop() {
                nativeControl(STOP, 0);
            }

            @Override
            public void onSeekTo(long position) {
                nativeControl(SEEK, position);
            }
        }, main);
        clock.forget();
        session.setActive(true);
    }

    private void release() {
        if (session != null) {
            session.setActive(false);
            session.release();
            session = null;
        }
    }
}
