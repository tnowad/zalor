package io.github.tnowad.zalor;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.graphics.drawable.Icon;
import android.media.AudioAttributes;
import android.media.AudioFocusRequest;
import android.media.AudioManager;
import android.media.MediaMetadata;
import android.media.session.MediaSession;
import android.media.session.PlaybackState;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.os.PowerManager;
import android.os.SystemClock;

/**
 * A playing voice message as a media session, for the buttons of a headset or a car and the
 * system's media controls (apps/zalor-android/src/voice_controls.rs). It names no chat and no
 * sender: the system shows it outside the app.
 *
 * <p>The media notification and {@link PlaybackService} come up with the message, started by the
 * user's press while the app is in front, and stay behind another app and on the lock screen. They
 * go when nothing plays any more, after ten minutes paused, or when zalor is swiped away. The
 * message holds the audio focus while it plays.
 */
final class VoiceControls {
    // As in voice_controls.rs.
    private static final int PLAY = 0;
    private static final int PAUSE = 1;
    private static final int STOP = 2;
    private static final int SEEK = 3;
    private static final int NEXT = 4;
    private static final int SPEED = 5;

    static final String ACTION_PLAY = "io.github.tnowad.zalor.voice.PLAY";
    static final String ACTION_PAUSE = "io.github.tnowad.zalor.voice.PAUSE";
    static final String ACTION_STOP = "io.github.tnowad.zalor.voice.STOP";
    static final String ACTION_NEXT = "io.github.tnowad.zalor.voice.NEXT";
    static final String ACTION_SPEED = "io.github.tnowad.zalor.voice.SPEED";
    static final int ID_PLAYBACK = 20;
    private static final String CHANNEL = "playback";
    private static final long PAUSED_MS = 10 * 60 * 1000;
    /** A paused message keeps zalor running for this long, as a player's controls do. */
    private static final long HOLDS_PAUSED_MS = 5 * 60 * 1000;
    /** Between one message and the next nothing plays for a moment. */
    private static final long ENDED_MS = 3000;
    /** As long as the next message may take to arrive, and a little. */
    private static final long LOADING_MS = 35 * 1000;

    private static native void nativeControl(int control, long argument);

    /** Whether what plays can go on without the activity, or hands it back. */
    private static native boolean nativeBackground(boolean on);

    private static native boolean nativeInCall();

    /** Whether this is a reason for the process to go on (voice_controls.rs). */
    private static native void nativeHolds(boolean holds);

    /** The one that has a notification up, for {@link PlaybackService}. */
    private static VoiceControls background;

    private final Context context;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final MediaClock clock = new MediaClock();
    private final VoiceRules rules = new VoiceRules();
    private final Earpiece earpiece;
    private MediaSession session;
    private boolean visible;
    /** No frame is drawn: the audio is worked on from voice_controls.rs. */
    private boolean alone;
    private String title = "";
    private boolean playing;
    private long id;
    private boolean hasNext;
    private int speed = 100;
    private AudioFocusRequest focus;
    private BroadcastReceiver noisy;
    private PowerManager.WakeLock awake;
    private final Runnable giveUp = this::end;
    private final Runnable pausedLong = () -> nativeHolds(false);
    private final Runnable ended = this::release;

    VoiceControls(Context context) {
        this.context = context.getApplicationContext();
        earpiece = new Earpiece(this.context, () -> pause());
    }

    static VoiceControls background() {
        return background;
    }

    static boolean inCall() {
        return nativeInCall();
    }

    /** UI thread. */
    void visible(boolean now) {
        visible = now;
        if (now) {
            if (alone) {
                alone = false;
                nativeBackground(false);
            }
            earpiece.listen(playing);
        } else if (session == null) {
            release();
        } else {
            earpiece.listen(false);
            if (playing && background != this) {
                goOn();
            }
            alone = background == this && nativeBackground(true);
            if (!alone) {
                release();
            }
        }
    }

    /** Any thread. A length of 0 says that nothing plays. */
    void update(String name, long now, long length, long position, boolean isPlaying,
            boolean next) {
        main.post(() -> {
            awake(false);
            if (length <= 0) {
                if (session != null) {
                    main.removeCallbacks(ended);
                    main.postDelayed(ended, ENDED_MS);
                }
                return;
            }
            main.removeCallbacks(ended);
            if (!visible && background != this) {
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
            boolean turned = isPlaying != playing;
            boolean other = now != id;
            boolean changed = turned || other || next != hasNext;
            title = name;
            playing = isPlaying;
            id = now;
            hasNext = next;
            if (other) {
                nativeControl(SPEED, speed);
                earpiece.another();
            }
            if (turned) {
                turned();
            }
            if (playing && background != this && visible) {
                goOn();
            }
            if (visible) {
                earpiece.listen(playing);
            }
            if (!clock.news(now, length, position, playing, speed / 100f,
                    SystemClock.elapsedRealtime()) && !changed) {
                return;
            }
            session.setMetadata(new MediaMetadata.Builder()
                    .putString(MediaMetadata.METADATA_KEY_TITLE, name)
                    .putString(MediaMetadata.METADATA_KEY_ARTIST, "zalor")
                    .putLong(MediaMetadata.METADATA_KEY_DURATION, length)
                    .build());
            state(position);
            if (changed) {
                post();
            }
        });
    }

    /** Any thread: the next message is being fetched, with nothing playing meanwhile. */
    void loading() {
        main.post(() -> awake(true));
    }

    private void awake(boolean on) {
        if (on) {
            if (awake == null) {
                awake = context.getSystemService(PowerManager.class)
                        .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "zalor:voice-next");
                awake.setReferenceCounted(false);
            }
            awake.acquire(LOADING_MS);
        } else if (awake != null && awake.isHeld()) {
            awake.release();
        }
    }

    private void state(long position) {
        long actions = PlaybackState.ACTION_PLAY | PlaybackState.ACTION_PAUSE
                | PlaybackState.ACTION_PLAY_PAUSE | PlaybackState.ACTION_STOP
                | PlaybackState.ACTION_SEEK_TO | PlaybackState.ACTION_SKIP_TO_PREVIOUS;
        if (hasNext) {
            actions |= PlaybackState.ACTION_SKIP_TO_NEXT;
        }
        // From Android 13 the system's controls are drawn from this, not from the notification.
        session.setPlaybackState(new PlaybackState.Builder()
                .setActions(actions)
                .addCustomAction(ACTION_SPEED, speedWords(context),
                        android.R.drawable.ic_media_ff)
                .addCustomAction(ACTION_STOP, context.getString(R.string.playback_stop),
                        android.R.drawable.ic_menu_close_clear_cancel)
                .setState(playing ? PlaybackState.STATE_PLAYING : PlaybackState.STATE_PAUSED,
                        position, playing ? speed / 100f : 0f)
                .build());
    }

    private String speedWords(Context at) {
        return at.getString(R.string.playback_speed, VoiceRules.speed(speed));
    }

    /** Play or pause: the focus, and how long it may stay paused. */
    private void turned() {
        main.removeCallbacks(giveUp);
        main.removeCallbacks(pausedLong);
        if (background == this) {
            holding();
        }
        if (playing) {
            rules.cancel();
            // A call of zalor's own holds the focus itself; a message under it leaves it be.
            if (!nativeInCall() && !askFocus()) {
                pause();
            }
        } else {
            main.postDelayed(giveUp, PAUSED_MS);
            if (!rules.waiting()) {
                dropFocus();
            }
        }
    }

    /** Starts the service that keeps it playing; the app is in front, as Android asks. */
    private void goOn() {
        background = this;
        try {
            context.startForegroundService(new Intent(context, PlaybackService.class));
        } catch (IllegalStateException e) {
            // Android 12: the app was no longer counted as in front.
            background = null;
            return;
        }
        main.removeCallbacks(pausedLong);
        holding();
        listenForNoise();
    }

    /** The notification is up: playing, it holds; paused, it does for a while yet. */
    private void holding() {
        nativeHolds(true);
        if (!playing) {
            main.postDelayed(pausedLong, HOLDS_PAUSED_MS);
        }
    }

    /**
     * The service is in the foreground. Behind another app only now does Android 15 grant audio
     * focus: without it the message would play over a call or another app, so it pauses.
     */
    void inForeground() {
        if (background == this && playing && !nativeInCall() && !askFocus()) {
            pause();
        }
    }

    private void play() {
        rules.cancel();
        if (!nativeInCall() && askFocus()) {
            nativeControl(PLAY, 0);
        }
    }

    private void pause() {
        nativeControl(PAUSE, 0);
    }

    /** The user's own pause: nothing goes on by itself afterwards. */
    private void paused() {
        rules.cancel();
        if (!playing) {
            dropFocus();
        }
        pause();
    }

    /** Stops the message and takes the notification down. */
    void end() {
        pause();
        release();
    }

    /** A button of the notification or of the system's controls. */
    void press(String action) {
        if (ACTION_PLAY.equals(action)) {
            play();
        } else if (ACTION_PAUSE.equals(action)) {
            paused();
        } else if (ACTION_NEXT.equals(action)) {
            next();
        } else if (ACTION_SPEED.equals(action)) {
            faster();
        } else if (ACTION_STOP.equals(action)) {
            nativeControl(STOP, 0);
            release();
        }
    }

    private void next() {
        rules.cancel();
        if (hasNext && !nativeInCall() && askFocus()) {
            nativeControl(NEXT, 0);
        }
    }

    private void faster() {
        speed = VoiceRules.faster(speed);
        nativeControl(SPEED, speed);
        if (session != null) {
            // The system counts on from here at the new speed, once it is told where.
            long position = session.getController().getPlaybackState() == null ? 0
                    : position(session.getController().getPlaybackState());
            clock.forget();
            state(position);
            post();
        }
    }

    private static long position(PlaybackState state) {
        long since = SystemClock.elapsedRealtime() - state.getLastPositionUpdateTime();
        return state.getPosition() + (long) (since * state.getPlaybackSpeed());
    }

    private void post() {
        if (background == this) {
            context.getSystemService(NotificationManager.class)
                    .notify(ID_PLAYBACK, notification(context));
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
                .setShowWhen(false)
                .setDeleteIntent(press(at, ACTION_STOP));
        Intent open = at.getPackageManager().getLaunchIntentForPackage(at.getPackageName());
        if (open != null) {
            builder.setContentIntent(PendingIntent.getActivity(at, ID_PLAYBACK, open,
                    PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT));
        }
        if (session != null) {
            builder.addAction(playing
                    ? button(at, android.R.drawable.ic_media_pause,
                            at.getString(R.string.playback_pause), ACTION_PAUSE)
                    : button(at, android.R.drawable.ic_media_play,
                            at.getString(R.string.playback_play), ACTION_PLAY));
            if (hasNext) {
                builder.addAction(button(at, android.R.drawable.ic_media_next,
                        at.getString(R.string.playback_next), ACTION_NEXT));
            }
            builder.addAction(button(at, android.R.drawable.ic_media_ff, speedWords(at),
                    ACTION_SPEED));
            builder.addAction(button(at, android.R.drawable.ic_menu_close_clear_cancel,
                    at.getString(R.string.playback_stop), ACTION_STOP));
            builder.setStyle(new Notification.MediaStyle()
                    .setMediaSession(session.getSessionToken())
                    .setShowActionsInCompactView(0, 1));
        }
        return builder.build();
    }

    private static PendingIntent press(Context at, String action) {
        return PendingIntent.getService(at, 0,
                new Intent(at, PlaybackService.class).setAction(action),
                PendingIntent.FLAG_IMMUTABLE);
    }

    private static Notification.Action button(Context at, int icon, String words,
            String action) {
        return new Notification.Action.Builder(Icon.createWithResource(at, icon), words,
                press(at, action)).build();
    }

    private boolean askFocus() {
        AudioManager audio = context.getSystemService(AudioManager.class);
        if (focus == null) {
            focus = new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT)
                    .setAudioAttributes(new AudioAttributes.Builder()
                            .setUsage(AudioAttributes.USAGE_MEDIA)
                            .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                            .build())
                    // Speech under a turned-down volume is lost: it waits instead.
                    .setWillPauseWhenDucked(true)
                    .setOnAudioFocusChangeListener(this::focusChanged, main)
                    .build();
        }
        return audio.requestAudioFocus(focus) == AudioManager.AUDIOFOCUS_REQUEST_GRANTED;
    }

    private void focusChanged(int change) {
        int what = rules.focus(change, playing);
        if (what == VoiceRules.PAUSE) {
            pause();
            if (change == VoiceRules.LOSS) {
                dropFocus();
            }
        } else if (what == VoiceRules.RESUME) {
            play();
        }
    }

    private void listenForNoise() {
        if (noisy != null) {
            return;
        }
        noisy = new BroadcastReceiver() {
            @Override
            public void onReceive(Context from, Intent intent) {
                paused();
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
                paused();
            }

            @Override
            public void onStop() {
                press(ACTION_STOP);
            }

            @Override
            public void onSeekTo(long position) {
                nativeControl(SEEK, position);
            }

            @Override
            public void onSkipToNext() {
                next();
            }

            @Override
            public void onSkipToPrevious() {
                nativeControl(SEEK, 0);
            }

            @Override
            public void onCustomAction(String action, android.os.Bundle extras) {
                press(action);
            }
        }, main);
        clock.forget();
        session.setActive(true);
    }

    private void release() {
        main.removeCallbacks(giveUp);
        main.removeCallbacks(ended);
        if (alone) {
            alone = false;
            nativeBackground(false);
        }
        earpiece.stop();
        rules.cancel();
        dropFocus();
        awake(false);
        if (noisy != null) {
            context.unregisterReceiver(noisy);
            noisy = null;
        }
        main.removeCallbacks(pausedLong);
        if (background == this) {
            background = null;
            PlaybackService.stop();
            nativeHolds(false);
        }
        playing = false;
        hasNext = false;
        id = 0;
        if (speed != 100) {
            speed = 100;
            nativeControl(SPEED, speed);
        }
        if (session != null) {
            session.setActive(false);
            session.release();
            session = null;
        }
    }
}
