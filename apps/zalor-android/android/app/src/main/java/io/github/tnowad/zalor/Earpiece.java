package io.github.tnowad.zalor;

import android.content.Context;
import android.hardware.Sensor;
import android.hardware.SensorEvent;
import android.hardware.SensorEventListener;
import android.hardware.SensorManager;
import android.media.AudioAttributes;
import android.media.AudioDeviceInfo;
import android.media.AudioFormat;
import android.media.AudioManager;
import android.media.AudioTrack;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.os.PowerManager;

/**
 * A voice message held to the ear plays in the earpiece with the screen off. Taken away again,
 * it pauses rather than go on from the loudspeaker. The player's own output cannot be routed,
 * so the samples are taken from it (voice_controls.rs) and played as a phone call's would be.
 * UI thread.
 */
final class Earpiece implements SensorEventListener {
    /** Takes the samples and gives their rate, 0 with nothing to play; or gives them back. */
    private static native int nativeTap(boolean on);

    private static native void nativePull(short[] out);

    private final Context context;
    private final AudioManager audio;
    private final Runnable pause;
    private final Sensor proximity;
    private final PowerManager.WakeLock screen;
    private boolean listening;
    private boolean near;
    private AudioTrack track;
    private Thread feeder;
    private volatile boolean running;

    Earpiece(Context context, Runnable pause) {
        this.context = context;
        this.pause = pause;
        audio = context.getSystemService(AudioManager.class);
        proximity = context.getSystemService(SensorManager.class)
                .getDefaultSensor(Sensor.TYPE_PROXIMITY);
        PowerManager power = context.getSystemService(PowerManager.class);
        screen = power.isWakeLockLevelSupported(PowerManager.PROXIMITY_SCREEN_OFF_WAKE_LOCK)
                ? power.newWakeLock(PowerManager.PROXIMITY_SCREEN_OFF_WAKE_LOCK, "zalor:voice")
                : null;
    }

    /** Listens while a message plays in the app; once at the ear, until taken away. */
    void listen(boolean wanted) {
        if (proximity == null || built(AudioDeviceInfo.TYPE_BUILTIN_EARPIECE) == null) {
            return;
        }
        SensorManager sensors = context.getSystemService(SensorManager.class);
        if (wanted && !listening) {
            listening = true;
            sensors.registerListener(this, proximity, SensorManager.SENSOR_DELAY_NORMAL,
                    new Handler(Looper.getMainLooper()));
        } else if (!wanted && listening && track == null) {
            listening = false;
            near = false;
            sensors.unregisterListener(this);
        }
    }

    /** The message in hand is another one. */
    void another() {
        if (track != null) {
            stopTrack();
            if (!startTrack()) {
                restore();
            }
        }
    }

    /** Nothing plays any more. */
    void stop() {
        leave();
        listen(false);
    }

    boolean atEar() {
        return track != null;
    }

    @Override
    public void onSensorChanged(SensorEvent event) {
        boolean now = event.values[0] < Math.min(proximity.getMaximumRange(), 5f);
        if (now == near || !listening) {
            return;
        }
        near = now;
        if (now) {
            enter();
        } else if (track != null) {
            pause.run();
            leave();
        }
    }

    @Override
    public void onAccuracyChanged(Sensor sensor, int accuracy) {
    }

    private void enter() {
        if (track != null || headset() || audio.getMode() != AudioManager.MODE_NORMAL
                || !startTrack()) {
            return;
        }
        audio.setMode(AudioManager.MODE_IN_COMMUNICATION);
        if (Build.VERSION.SDK_INT >= 31) {
            for (AudioDeviceInfo device : audio.getAvailableCommunicationDevices()) {
                if (device.getType() == AudioDeviceInfo.TYPE_BUILTIN_EARPIECE) {
                    audio.setCommunicationDevice(device);
                }
            }
        } else {
            audio.setSpeakerphoneOn(false);
        }
        if (screen != null) {
            // No message is longer; a lost sensor must not keep the screen off for good.
            screen.acquire(10 * 60 * 1000);
        }
    }

    private void leave() {
        if (track == null) {
            return;
        }
        stopTrack();
        restore();
    }

    private void restore() {
        // A call that started meanwhile has set the mode and route for itself.
        if (!VoiceControls.inCall()) {
            if (Build.VERSION.SDK_INT >= 31) {
                audio.clearCommunicationDevice();
            }
            audio.setMode(AudioManager.MODE_NORMAL);
        }
        if (screen != null && screen.isHeld()) {
            screen.release(PowerManager.RELEASE_FLAG_WAIT_FOR_NO_PROXIMITY);
        }
    }

    private boolean startTrack() {
        int rate = nativeTap(true);
        if (rate <= 0) {
            return false;
        }
        int least = AudioTrack.getMinBufferSize(rate, AudioFormat.CHANNEL_OUT_MONO,
                AudioFormat.ENCODING_PCM_16BIT);
        AudioTrack made;
        try {
            made = new AudioTrack.Builder()
                    .setAudioAttributes(new AudioAttributes.Builder()
                            .setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION)
                            .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                            .build())
                    .setAudioFormat(new AudioFormat.Builder()
                            .setSampleRate(rate)
                            .setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
                            .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                            .build())
                    .setBufferSizeInBytes(Math.max(least, rate / 5))
                    .build();
            made.play();
        } catch (IllegalArgumentException | IllegalStateException
                | UnsupportedOperationException e) {
            nativeTap(false);
            return false;
        }
        track = made;
        running = true;
        short[] samples = new short[Math.max(rate / 50, 1)];
        feeder = new Thread(() -> {
            while (running) {
                nativePull(samples);
                if (made.write(samples, 0, samples.length) <= 0) {
                    return;
                }
            }
        }, "zalor-earpiece");
        feeder.start();
        return true;
    }

    private void stopTrack() {
        running = false;
        // Stopping first ends a write that waits for room.
        track.pause();
        track.flush();
        try {
            feeder.join(500);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        }
        track.release();
        track = null;
        feeder = null;
        nativeTap(false);
    }

    private AudioDeviceInfo built(int type) {
        for (AudioDeviceInfo device : audio.getDevices(AudioManager.GET_DEVICES_OUTPUTS)) {
            if (device.getType() == type) {
                return device;
            }
        }
        return null;
    }

    private boolean headset() {
        int[] types = {AudioDeviceInfo.TYPE_WIRED_HEADSET, AudioDeviceInfo.TYPE_WIRED_HEADPHONES,
                AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, AudioDeviceInfo.TYPE_BLUETOOTH_SCO,
                AudioDeviceInfo.TYPE_USB_HEADSET,
                // TYPE_BLE_HEADSET, from Android 12.
                26};
        for (int type : types) {
            if (built(type) != null) {
                return true;
            }
        }
        return false;
    }
}
