package io.github.tnowad.zalor;

import android.app.Activity;
import android.app.Application;
import android.content.Intent;
import android.media.AudioAttributes;
import android.media.AudioFocusRequest;
import android.media.AudioManager;
import android.os.Bundle;
import android.speech.tts.TextToSpeech;
import android.speech.tts.UtteranceProgressListener;

import java.util.Locale;

/**
 * "Read aloud" with the phone's own voice (FileActions.speak). Nothing is bound until the user
 * asks for a reading, and it is let go when the reading stops or zalor leaves the screen. All
 * but {@link #state} runs on the UI thread.
 */
final class Speaker implements Application.ActivityLifecycleCallbacks {
    // speech_ui's states, as platform.rs reads them.
    static final int UNAVAILABLE = 0;
    static final int IDLE = 1;
    static final int SPEAKING = 2;

    /** Letters that Vietnamese has and the other languages a message may be in mostly have not. */
    private static final String VIETNAMESE = "\u0103\u0111\u01a1\u01b0\u1ea1\u1ea3\u1ea5\u1ea7"
            + "\u1ead\u1eaf\u1eb1\u1eb7\u1ebf\u1ec1\u1ec7\u1ecb\u1ecd\u1ed1\u1ed3\u1ed9"
            + "\u1edb\u1edd\u1ee3\u1ee5\u1ee7\u1ee9\u1eeb\u1ef1";

    private final Activity activity;
    private TextToSpeech voice;
    private volatile boolean speaking;
    private volatile Boolean installed;
    /** Waits for the engine to start. */
    private String pending;
    private boolean ready;
    /** Held while reading: a voice message pauses for it, and a call or a message ends it. */
    private AudioFocusRequest focus;

    Speaker(Activity activity) {
        this.activity = activity;
        activity.getApplication().registerActivityLifecycleCallbacks(this);
    }

    /** Callable from any thread. */
    int state() {
        Boolean found = installed;
        if (found == null) {
            found = !activity.getPackageManager()
                    .queryIntentServices(new Intent(TextToSpeech.Engine.INTENT_ACTION_TTS_SERVICE), 0)
                    .isEmpty();
            installed = found;
        }
        return !found ? UNAVAILABLE : speaking ? SPEAKING : IDLE;
    }

    /** Reads {@code text}, or stops when it is null. */
    void speak(String text) {
        if (text == null || text.isEmpty()) {
            stop();
            return;
        }
        // Not over a call of zalor's own, nor where another sound keeps the focus.
        if (VoiceControls.inCall() || !askFocus()) {
            stop();
            return;
        }
        speaking = true;
        pending = text;
        if (voice == null) {
            ready = false;
            voice = new TextToSpeech(activity.getApplicationContext(), this::started);
        } else if (ready) {
            say();
        }
    }

    private void started(int status) {
        // Stopped before the engine came up.
        if (voice == null) {
            return;
        }
        if (status != TextToSpeech.SUCCESS) {
            installed = false;
            stop();
            return;
        }
        ready = true;
        voice.setOnUtteranceProgressListener(new UtteranceProgressListener() {
            @Override
            public void onStart(String id) {}

            @Override
            public void onDone(String id) {
                speaking = false;
                activity.runOnUiThread(Speaker.this::dropFocusIfQuiet);
            }

            @Override
            @SuppressWarnings("deprecation")
            public void onError(String id) {
                speaking = false;
                activity.runOnUiThread(Speaker.this::dropFocusIfQuiet);
            }
        });
        say();
    }

    private void say() {
        String text = pending;
        pending = null;
        if (text == null) {
            return;
        }
        Locale wanted = vietnamese(text) ? new Locale("vi", "VN") : Locale.getDefault();
        if (voice.isLanguageAvailable(wanted) >= TextToSpeech.LANG_AVAILABLE) {
            voice.setLanguage(wanted);
        }
        int most = TextToSpeech.getMaxSpeechInputLength();
        String said = text.length() > most ? text.substring(0, most) : text;
        if (voice.speak(said, TextToSpeech.QUEUE_FLUSH, null, "zalor") != TextToSpeech.SUCCESS) {
            stop();
        }
    }

    private boolean askFocus() {
        AudioManager audio = activity.getSystemService(AudioManager.class);
        if (focus == null) {
            focus = new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT)
                    .setAudioAttributes(new AudioAttributes.Builder()
                            .setUsage(AudioAttributes.USAGE_MEDIA)
                            .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                            .build())
                    .setOnAudioFocusChangeListener(change -> {
                        if (change < 0) {
                            stop();
                        }
                    })
                    .build();
        }
        return audio.requestAudioFocus(focus) == AudioManager.AUDIOFOCUS_REQUEST_GRANTED;
    }

    private void dropFocusIfQuiet() {
        if (!speaking && focus != null) {
            activity.getSystemService(AudioManager.class).abandonAudioFocusRequest(focus);
            focus = null;
        }
    }

    static boolean vietnamese(String text) {
        String lower = text.toLowerCase(Locale.ROOT);
        for (int i = 0; i < lower.length(); i++) {
            if (VIETNAMESE.indexOf(lower.charAt(i)) >= 0) {
                return true;
            }
        }
        return false;
    }

    private void stop() {
        speaking = false;
        pending = null;
        ready = false;
        if (voice != null) {
            voice.stop();
            voice.shutdown();
            voice = null;
        }
        dropFocusIfQuiet();
    }

    /** Out of sight is also where the app lock comes down: nothing is read on from there. */
    @Override
    public void onActivityStopped(Activity a) {
        if (a == activity) {
            stop();
        }
    }

    @Override
    public void onActivityDestroyed(Activity a) {
        if (a == activity) {
            stop();
            a.getApplication().unregisterActivityLifecycleCallbacks(this);
        }
    }

    @Override
    public void onActivityCreated(Activity a, Bundle state) {}

    @Override
    public void onActivityStarted(Activity a) {}

    @Override
    public void onActivityResumed(Activity a) {}

    @Override
    public void onActivityPaused(Activity a) {}

    @Override
    public void onActivitySaveInstanceState(Activity a, Bundle state) {}
}
