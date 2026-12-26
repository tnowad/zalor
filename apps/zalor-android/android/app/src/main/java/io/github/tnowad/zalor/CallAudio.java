package io.github.tnowad.zalor;

import android.Manifest;
import android.app.Activity;
import android.content.Context;
import android.media.AudioAttributes;
import android.media.AudioDeviceCallback;
import android.media.AudioDeviceInfo;
import android.media.AudioFocusRequest;
import android.media.AudioFormat;
import android.media.AudioManager;
import android.media.AudioRecord;
import android.media.AudioTrack;
import android.media.MediaRecorder;
import android.media.audiofx.AcousticEchoCanceler;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.os.PowerManager;
import android.os.SystemClock;
import android.util.Log;
import android.widget.Toast;

import java.util.Arrays;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.function.Supplier;

/**
 * The audio of one call: communication mode, audio focus, routing, the platform's echo canceller,
 * the screen off while the phone is at the ear, and the two streams. {@link #stop} undoes all of
 * it. If the process dies instead, Android drops the mode, the focus and the wake lock itself.
 */
@SuppressWarnings("deprecation") // routing before Android 12
final class CallAudio {
    /** The call's format: 16 kHz mono, 20 ms at a time. */
    private static final int RATE = 16000;
    private static final int FRAME = 320;

    private static native void nativeCaptured(long session, short[] samples, int count);

    private static native void nativePlayback(long session, short[] out);

    private static native void nativeError(long session, String message);

    final long session;
    private final Context context;
    /** The activity that shows, or none: the call goes on without. */
    private final Supplier<Activity> shown;
    private final AudioManager audio;
    private final PowerManager.WakeLock proximity;
    private volatile boolean running;
    /** What the user picked with the loudspeaker switch; {@code null}: by the kind of call. */
    private Boolean speakerChoice;
    private boolean video;
    private boolean speaker;
    /** The private output picked in the route menu ({@link CallRoute}); none: the usual one. */
    private int picked = CallRoute.NONE;
    /** Whether the system's call handling moves the sound (CallTelecom). */
    private boolean telecom;
    /** The route last asked of it, so that what the user picks on a car or watch stays. */
    private int asked = CallRoute.NONE;
    /** Whether {@link #picked} came from the menu and has not been asked for. */
    private boolean choosing;
    /** Whether a headset just left. */
    private boolean unplugged;
    /** Whether a headset was there when the call was last routed. */
    private boolean hadHeadset;
    /** Silence until then, while the app is told that the headset went. */
    private volatile long holdUntil;
    private AudioFocusRequest focus;
    private Thread capture;
    private Thread playback;

    private final AudioDeviceCallback devices = new AudioDeviceCallback() {
        @Override
        public void onAudioDevicesAdded(AudioDeviceInfo[] added) {
            route();
        }

        @Override
        public void onAudioDevicesRemoved(AudioDeviceInfo[] removed) {
            route();
        }
    };

    /** Whether the user may be asked for the microphone. */
    private final boolean ask;

    CallAudio(Context context, Supplier<Activity> shown, long session, boolean ask) {
        this.ask = ask;
        this.context = context;
        this.shown = shown;
        this.session = session;
        audio = (AudioManager) context.getSystemService(Context.AUDIO_SERVICE);
        PowerManager power = (PowerManager) context.getSystemService(Context.POWER_SERVICE);
        proximity = power.isWakeLockLevelSupported(PowerManager.PROXIMITY_SCREEN_OFF_WAKE_LOCK)
                ? power.newWakeLock(PowerManager.PROXIMITY_SCREEN_OFF_WAKE_LOCK, "zalor:call")
                : null;
    }

    synchronized void start() {
        running = true;
        focus = new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT)
                .setAudioAttributes(attributes())
                .build();
        audio.requestAudioFocus(focus);
        audio.setMode(AudioManager.MODE_IN_COMMUNICATION);
        audio.registerAudioDeviceCallback(devices, new Handler(Looper.getMainLooper()));
        CallTelecom.watch(this::route);
        route();
        volumeKeys(AudioManager.STREAM_VOICE_CALL);
        playback = new Thread(this::play, "zalor-call-playback");
        capture = new Thread(this::record, "zalor-call-capture");
        playback.start();
        capture.start();
    }

    void stop() {
        synchronized (this) {
            if (!running) {
                return;
            }
            running = false;
        }
        CallTelecom.watch(null);
        join(capture);
        join(playback);
        synchronized (this) {
            audio.unregisterAudioDeviceCallback(devices);
            atEar(false);
            if (Build.VERSION.SDK_INT >= 31) {
                audio.clearCommunicationDevice();
            } else {
                bluetooth(false);
                audio.setSpeakerphoneOn(false);
            }
            audio.setMode(AudioManager.MODE_NORMAL);
            audio.abandonAudioFocusRequest(focus);
        }
        volumeKeys(AudioManager.USE_DEFAULT_STREAM_TYPE);
    }

    /** A new activity shows while the call runs. */
    synchronized void shown() {
        if (running) {
            volumeKeys(AudioManager.STREAM_VOICE_CALL);
        }
    }

    private void volumeKeys(int stream) {
        Activity activity = shown.get();
        if (activity != null) {
            activity.runOnUiThread(() -> activity.setVolumeControlStream(stream));
        }
    }

    private static void join(Thread thread) {
        if (thread == null) {
            return; // start() failed before making it
        }
        try {
            thread.join(2000);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        }
    }

    synchronized boolean speakerOn() {
        return speaker;
    }

    synchronized void setSpeaker(boolean on) {
        speakerChoice = on;
        choosing = true;
        route();
    }

    /** The route in use and those there are, packed ({@link CallRoute#pack}). */
    synchronized int routes() {
        if (!running) {
            return 0;
        }
        if (CallTelecom.routing()) {
            return CallRoute.pack(CallTelecom.route(), CallTelecom.routes());
        }
        int mask = available();
        return CallRoute.pack(
                speaker ? CallRoute.SPEAKER : CallRoute.privateRoute(mask, picked), mask);
    }

    /** The route menu's choice. */
    synchronized void pick(int route) {
        if (route != CallRoute.SPEAKER) {
            picked = route;
        }
        setSpeaker(route == CallRoute.SPEAKER);
    }

    private int available() {
        int mask = CallRoute.bit(CallRoute.SPEAKER);
        for (AudioDeviceInfo d : audio.getDevices(AudioManager.GET_DEVICES_OUTPUTS)) {
            mask |= CallRoute.bit(kind(d.getType()));
        }
        return mask;
    }

    private static int kind(int type) {
        switch (type) {
            case AudioDeviceInfo.TYPE_BUILTIN_EARPIECE:
                return CallRoute.EARPIECE;
            case AudioDeviceInfo.TYPE_BUILTIN_SPEAKER:
                return CallRoute.SPEAKER;
            case AudioDeviceInfo.TYPE_BLUETOOTH_SCO:
            case AudioDeviceInfo.TYPE_BLE_HEADSET:
            case AudioDeviceInfo.TYPE_HEARING_AID:
                return CallRoute.BLUETOOTH;
            default:
                return headset(type) ? CallRoute.WIRED : CallRoute.NONE;
        }
    }

    /** A video call is held in front of the face: the loudspeaker unless a headset is there. */
    synchronized void setVideo() {
        video = true;
        route();
    }

    private static boolean headset(int type) {
        return type == AudioDeviceInfo.TYPE_WIRED_HEADSET
                || type == AudioDeviceInfo.TYPE_WIRED_HEADPHONES
                || type == AudioDeviceInfo.TYPE_USB_HEADSET
                || type == AudioDeviceInfo.TYPE_BLUETOOTH_SCO
                || type == AudioDeviceInfo.TYPE_BLE_HEADSET
                || type == AudioDeviceInfo.TYPE_HEARING_AID;
    }

    private synchronized void route() {
        if (!running) {
            return;
        }
        boolean external = false;
        boolean earpiece = false;
        boolean bluetooth = false;
        for (AudioDeviceInfo d : audio.getDevices(AudioManager.GET_DEVICES_OUTPUTS)) {
            external |= headset(d.getType());
            earpiece |= d.getType() == AudioDeviceInfo.TYPE_BUILTIN_EARPIECE;
            bluetooth |= d.getType() == AudioDeviceInfo.TYPE_BLUETOOTH_SCO;
        }
        // A headset that goes away mid-call must not hand the call to the loudspeaker: it goes
        // to the earpiece, and the loudspeaker stays a button the user presses.
        if (hadHeadset && !external && speakerChoice == null && earpiece) {
            speakerChoice = false;
        }
        // A tablet has nowhere private to go: nothing plays until the app is told to.
        if (hadHeadset && !external && !earpiece && !Boolean.TRUE.equals(speakerChoice)) {
            holdUntil = SystemClock.elapsedRealtime() + 1000;
            // zalor_backend::platform_media::OUTPUT_LOST
            nativeError(session, "the headset went away");
        } else if (hadHeadset && !external) {
            // Said on screen: the sound is somewhere else now.
            int words = earpiece && !Boolean.TRUE.equals(speakerChoice)
                    ? R.string.call_headset_gone_earpiece
                    : R.string.call_headset_gone_speaker;
            new Handler(Looper.getMainLooper()).post(
                    () -> Toast.makeText(context, words, Toast.LENGTH_LONG).show());
        }
        unplugged |= hadHeadset && !external;
        hadHeadset = external;
        // A tablet has no earpiece.
        speaker = speakerChoice != null ? speakerChoice : !external && (video || !earpiece);
        if (CallTelecom.routing()) {
            routeByTelecom(external);
            return;
        }
        if (telecom) {
            telecom = false;
            asked = CallRoute.NONE;
        }
        // What the menu picked, while it is there.
        int chosen = CallRoute.has(available(), picked) ? picked : CallRoute.NONE;
        choosing = false;
        unplugged = false;
        if (Build.VERSION.SDK_INT >= 31) {
            AudioDeviceInfo pick = null;
            for (AudioDeviceInfo d : audio.getAvailableCommunicationDevices()) {
                int type = d.getType();
                if (!speaker && chosen != CallRoute.NONE) {
                    if (kind(type) == chosen) {
                        pick = d;
                        break;
                    }
                    continue;
                }
                if (speaker ? type == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER : headset(type)) {
                    pick = d;
                    break;
                }
                if (!speaker && type == AudioDeviceInfo.TYPE_BUILTIN_EARPIECE) {
                    pick = d; // until a headset turns up further down the list
                }
            }
            if (pick != null) {
                try {
                    audio.setCommunicationDevice(pick);
                } catch (IllegalArgumentException e) {
                    // Unplugged since the list was read: its removal routes again. This runs on
                    // the main thread too, where an exception would end the app.
                    Log.w("zalor", "cannot route the call to a device of type " + pick.getType());
                }
            }
        } else {
            bluetooth(!speaker && bluetooth
                    && (chosen == CallRoute.NONE || chosen == CallRoute.BLUETOOTH));
            audio.setSpeakerphoneOn(speaker);
        }
        atEar(!speaker && (chosen == CallRoute.NONE ? !external
                : chosen == CallRoute.EARPIECE));
    }

    /**
     * With system call handling the route is Telecom's: it is asked only for what zalor itself
     * decides (the switch, the menu, a video call, a headset that left).
     */
    private void routeByTelecom(boolean external) {
        if (!telecom) {
            telecom = true;
            if (Build.VERSION.SDK_INT >= 31) {
                audio.clearCommunicationDevice();
            } else {
                bluetooth(false);
                audio.setSpeakerphoneOn(false);
            }
        }
        int mask = CallTelecom.routes();
        int now = CallTelecom.route();
        if (choosing || unplugged || video && !external && speakerChoice == null) {
            int wanted = speaker ? CallRoute.SPEAKER : CallRoute.privateRoute(mask, picked);
            if (choosing || wanted != asked) {
                asked = wanted;
                CallTelecom.requestRoute(wanted);
            }
            choosing = false;
            unplugged = false;
        }
        speaker = now == CallRoute.SPEAKER;
        atEar(now == CallRoute.EARPIECE);
    }

    private void bluetooth(boolean on) {
        if (on && !audio.isBluetoothScoOn()) {
            audio.startBluetoothSco();
            audio.setBluetoothScoOn(true);
        } else if (!on && audio.isBluetoothScoOn()) {
            audio.setBluetoothScoOn(false);
            audio.stopBluetoothSco();
        }
    }

    /** Turns the screen off while something is close to it, when the earpiece is in use. */
    private void atEar(boolean on) {
        if (proximity == null || proximity.isHeld() == on) {
            return;
        }
        if (on) {
            proximity.acquire();
        } else {
            proximity.release();
        }
    }

    private static AudioAttributes attributes() {
        return new AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION)
                .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                .build();
    }

    private static AudioFormat format(int channels) {
        return new AudioFormat.Builder()
                .setSampleRate(RATE)
                .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                .setChannelMask(channels)
                .build();
    }

    private void play() {
        int min = AudioTrack.getMinBufferSize(
                RATE, AudioFormat.CHANNEL_OUT_MONO, AudioFormat.ENCODING_PCM_16BIT);
        AudioTrack track;
        try {
            track = new AudioTrack.Builder()
                    .setAudioAttributes(attributes())
                    .setAudioFormat(format(AudioFormat.CHANNEL_OUT_MONO))
                    .setBufferSizeInBytes(Math.max(min, FRAME * 2 * 2))
                    .build();
            track.play();
        } catch (IllegalArgumentException | IllegalStateException
                | UnsupportedOperationException e) {
            nativeError(session, "cannot open the audio devices: no output device: " + e);
            return;
        }
        short[] frame = new short[FRAME];
        while (running) {
            nativePlayback(session, frame);
            if (SystemClock.elapsedRealtime() < holdUntil) {
                Arrays.fill(frame, (short) 0);
            }
            int written = track.write(frame, 0, FRAME);
            if (written < 0) {
                nativeError(session, "the loudspeaker stopped (" + written + ")");
                break;
            }
        }
        track.release();
    }

    /** Waits for the user when the microphone is not yet allowed. */
    private boolean microphoneAllowed() {
        if (Permissions.granted(context, Manifest.permission.RECORD_AUDIO)) {
            return true;
        }
        Activity activity = shown.get();
        if (!ask || activity == null) {
            return false; // refused earlier in this call, or nobody to ask
        }
        CountDownLatch answered = new CountDownLatch(1);
        Permissions.request(
                activity, Manifest.permission.RECORD_AUDIO, granted -> answered.countDown());
        try {
            while (running && !answered.await(100, TimeUnit.MILLISECONDS)) {
                // Until the user answers or the call ends.
            }
        } catch (InterruptedException e) {
            return false;
        }
        return Permissions.granted(context, Manifest.permission.RECORD_AUDIO);
    }

    /** Waits for the microphone to be allowed in the system's settings; false: the call ended. */
    private boolean allowedLater() {
        try {
            while (running
                    && !Permissions.granted(context, Manifest.permission.RECORD_AUDIO)) {
                Thread.sleep(500);
            }
        } catch (InterruptedException e) {
            return false;
        }
        return running;
    }

    private void record() {
        if (!microphoneAllowed()) {
            if (!running) {
                return;
            }
            // zalor_backend::platform_media::MICROPHONE_DENIED: the app says it.
            nativeError(session, "microphone permission denied");
            if (!allowedLater()) {
                return;
            }
            // zalor_backend::platform_media::MICROPHONE_ALLOWED
            nativeError(session, "microphone permission granted");
        }
        int min = AudioRecord.getMinBufferSize(
                RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT);
        AudioRecord record = null;
        AcousticEchoCanceler echo = null;
        try {
            record = new AudioRecord.Builder()
                    // This source brings the platform's echo canceller and noise suppression.
                    .setAudioSource(MediaRecorder.AudioSource.VOICE_COMMUNICATION)
                    .setAudioFormat(format(AudioFormat.CHANNEL_IN_MONO))
                    .setBufferSizeInBytes(Math.max(min, FRAME * 2 * 4))
                    .build();
            if (AcousticEchoCanceler.isAvailable()) {
                echo = AcousticEchoCanceler.create(record.getAudioSessionId());
                if (echo != null) {
                    echo.setEnabled(true);
                }
            }
            record.startRecording();
            short[] frame = new short[FRAME];
            while (running) {
                int read = record.read(frame, 0, FRAME);
                if (read < 0) {
                    nativeError(session, "the microphone stopped (" + read + ")");
                    break;
                }
                nativeCaptured(session, frame, read);
            }
        } catch (IllegalArgumentException | IllegalStateException | SecurityException
                | UnsupportedOperationException e) {
            nativeError(session, "cannot open the audio devices: no input device: " + e);
        } finally {
            if (echo != null) {
                echo.release();
            }
            if (record != null) {
                record.release();
            }
        }
    }
}
