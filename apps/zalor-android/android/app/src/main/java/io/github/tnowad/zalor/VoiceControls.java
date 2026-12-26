package io.github.tnowad.zalor;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.media.AudioAttributes;
import android.media.AudioFocusRequest;
import android.media.AudioManager;
import android.media.MediaMetadata;
import android.media.session.MediaSession;
import android.media.session.PlaybackState;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;

/**
 * A playing voice message as a media session, for the buttons of a headset or a car and the
 * system's media controls (apps/zalor-android/src/voice_controls.rs). It names no chat and no
 * sender: the system shows it outside the app.
 *
 * Behind another app a message that is playing goes on with a media notification
 * ({@link PlaybackService}); it ends with the message, after ten minutes paused, when a call
 * comes, or when zalor is swiped away. Nothing after it starts there.
 */
final class VoiceControls {
    // As in voice_controls.rs.
    private static final int PLAY = 0;
    private static final int PAUSE = 1;
    private static final int STOP = 2;
    private static final int SEEK = 3;

    static final String ACTION_PLAY = "io.github.tnowad.zalor.voice.PLAY";
    static final String ACTION_PAUSE = "io.github.tnowad.zalor.voice.PAUSE";
    static final String ACTION_STOP = "io.github.tnowad.zalor.voice.STOP";
    static final int ID_PLAYBACK = 20;
    private static final String CHANNEL = "playback";
    private static final long PAUSED_MS = 10 * 60 * 1000;

    private static native void nativeControl(int control, long position);

    /** Whether what plays can go on without the activity, or hands it back. */
    private static native boolean nativeBackground(boolean on);

    /** The one that has a notification up, for {@link PlaybackService}. */
    private static VoiceControls background;

    private final Context context;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final MediaClock clock = new MediaClock();
    private MediaSession session;
    private boolean visible;
    private String title = "";
    private boolean playing;
    private AudioFocusRequest focus;
    private BroadcastReceiver noisy;
    private final Runnable giveUp = this::end;

    VoiceControls(Context context) {
        this.context = context.getApplicationContext();
    }

    static VoiceControls background() {
        return background;
    }

    /** UI thread. */
    void visible(boolean now) {
        visible = now;
        if (now) {
            foreground();
        } else if (session == null || !playing || !goOn()) {
            release();
        }
    }

    /** Any thread. A length of 0 says that nothing plays. */
    void update(String name, long id, long length, long position, boolean now) {
        main.post(() -> {
            if ((!visible && background != this) || length <= 0) {
                release();
                return;
            }
            if (session == null) {
                // A destroyed activity's message still playing alone gives way to this one.
                if (background != null && background != this) {
                    background.end();
                }
                start();
            }
            boolean turned = now != playing;
            title = name;
            playing = now;
            if (!clock.news(id, length, position, now, SystemClock.elapsedRealtime())) {
                return;
            }
            session.setMetadata(new MediaMetadata.Builder()
                    .putString(MediaMetadata.METADATA_KEY_TITLE, name)
                    .putString(MediaMetadata.METADATA_KEY_ARTIST, "zalor")
                    .putLong(MediaMetadata.METADATA_KEY_DURATION, length)
                    .build());
            session.setPlaybackState(new PlaybackState.Builder()
                    .setActions(PlaybackState.ACTION_PLAY | PlaybackState.ACTION_PAUSE
                            | PlaybackState.ACTION_PLAY_PAUSE | PlaybackState.ACTION_STOP
                            | PlaybackState.ACTION_SEEK_TO)
                    .setState(now ? PlaybackState.STATE_PLAYING : PlaybackState.STATE_PAUSED,
                            position, now ? 1f : 0f)
                    .build());
            if (turned && background == this) {
                context.getSystemService(NotificationManager.class)
                        .notify(ID_PLAYBACK, notification(context));
                waitWhilePaused();
            }
        });
    }

    /** Puts up the notification. False where that is not to be had: the message stops. */
    private boolean goOn() {
        if (!nativeBackground(true)) {
            return false;
        }
        background = this;
        try {
            context.startForegroundService(new Intent(context, PlaybackService.class));
        } catch (IllegalStateException e) {
            // Android 12: the app was no longer counted as in front.
            nativeControl(PAUSE, 0);
            return false;
        }
        listenForNoise();
        waitWhilePaused();
        return true;
    }

    /**
     * The service is in the foreground: only now does Android 15 grant audio focus. Without it
     * the message would play over a call or another app, so it pauses.
     */
    void inForeground() {
        if (background == this && playing && !askFocus()) {
            nativeControl(PAUSE, 0);
        }
    }

    /** The system's or the headset's Play. */
    private void play() {
        if (background != this || askFocus()) {
            nativeControl(PLAY, 0);
        }
    }

    /** The activity draws again: its player has the message back. */
    private void foreground() {
        if (background != this) {
            return;
        }
        background = null;
        main.removeCallbacks(giveUp);
        dropFocus();
        nativeBackground(false);
        PlaybackService.stop();
    }

    private void waitWhilePaused() {
        main.removeCallbacks(giveUp);
        if (!playing) {
            main.postDelayed(giveUp, PAUSED_MS);
        }
    }

    /** Stops the message and takes the notification down. */
    void end() {
        nativeControl(PAUSE, 0);
        release();
    }

    /** A button of the notification. */
    void press(String action) {
        if (ACTION_PLAY.equals(action)) {
            play();
        } else if (ACTION_PAUSE.equals(action)) {
            nativeControl(PAUSE, 0);
        } else if (ACTION_STOP.equals(action)) {
            nativeControl(STOP, 0);
        }
    }

    /** The media notification; the app's own words only, on the lock screen too. */
    Notification notification(Context at) {
        NotificationManager manager = at.getSystemService(NotificationManager.class);
        manager.createNotificationChannel(new NotificationChannel(CHANNEL,
                at.getString(R.string.playback_channel), NotificationManager.IMPORTANCE_LOW));
        Notification.Builder builder = new Notification.Builder(at, CHANNEL)
                .setSmallIcon(android.R.drawable.ic_media_play)
                .setContentTitle(title)
                .setContentText("zalor")
                .setVisibility(Notification.VISIBILITY_PUBLIC)
                .setOnlyAlertOnce(true)
                .setShowWhen(false);
        Intent open = at.getPackageManager().getLaunchIntentForPackage(at.getPackageName());
        if (open != null) {
            builder.setContentIntent(PendingIntent.getActivity(at, ID_PLAYBACK, open,
                    PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT));
        }
        if (session != null) {
            builder.addAction(playing
                    ? button(at, android.R.drawable.ic_media_pause, R.string.playback_pause,
                            ACTION_PAUSE)
                    : button(at, android.R.drawable.ic_media_play, R.string.playback_play,
                            ACTION_PLAY));
            builder.addAction(button(at, android.R.drawable.ic_menu_close_clear_cancel,
                    R.string.playback_stop, ACTION_STOP));
            builder.setStyle(new Notification.MediaStyle()
                    .setMediaSession(session.getSessionToken())
                    .setShowActionsInCompactView(0, 1));
        }
        return builder.build();
    }

    private static Notification.Action button(Context at, int icon, int words, String action) {
        PendingIntent press = PendingIntent.getService(at, 0,
                new Intent(at, PlaybackService.class).setAction(action),
                PendingIntent.FLAG_IMMUTABLE);
        return new Notification.Action.Builder(
                android.graphics.drawable.Icon.createWithResource(at, icon),
                at.getString(words), press).build();
    }

    private boolean askFocus() {
        AudioManager audio = context.getSystemService(AudioManager.class);
        if (focus == null) {
            focus = new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT)
                    .setAudioAttributes(new AudioAttributes.Builder()
                            .setUsage(AudioAttributes.USAGE_MEDIA)
                            .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                            .build())
                    // A call, another player: whatever takes it, the message waits.
                    .setOnAudioFocusChangeListener(change -> {
                        if (change < 0) {
                            nativeControl(PAUSE, 0);
                        }
                    }, main)
                    .build();
        }
        return audio.requestAudioFocus(focus) == AudioManager.AUDIOFOCUS_REQUEST_GRANTED;
    }

    private void listenForNoise() {
        noisy = new BroadcastReceiver() {
            @Override
            public void onReceive(Context from, Intent intent) {
                nativeControl(PAUSE, 0);
            }
        };
        IntentFilter filter = new IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY);
        if (Build.VERSION.SDK_INT >= 33) {
            context.registerReceiver(noisy, filter, Context.RECEIVER_NOT_EXPORTED);
        } else {
            context.registerReceiver(noisy, filter);
        }
    }

    private void dropFocus() {
        if (focus != null) {
            context.getSystemService(AudioManager.class).abandonAudioFocusRequest(focus);
            focus = null;
        }
        if (noisy != null) {
            context.unregisterReceiver(noisy);
            noisy = null;
        }
    }

    private void start() {
        session = new MediaSession(context, "zalor voice");
        session.setCallback(new MediaSession.Callback() {
            @Override
            public void onPlay() {
                play();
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
        foreground();
        playing = false;
        if (session != null) {
            session.setActive(false);
            session.release();
            session = null;
        }
    }
}
