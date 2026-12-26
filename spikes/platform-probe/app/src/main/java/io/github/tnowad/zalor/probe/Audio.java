package io.github.tnowad.zalor.probe;

import android.Manifest;
import android.content.Context;
import android.content.pm.PackageManager;
import android.media.AudioAttributes;
import android.media.AudioFocusRequest;
import android.media.AudioFormat;
import android.media.AudioManager;
import android.media.AudioRecord;
import android.media.AudioRecordingConfiguration;
import android.media.AudioTrack;
import android.media.MediaRecorder;
import android.os.Build;

/**
 * One S5 test: play three seconds of beeps (as a voice message does: media usage with transient
 * focus, VoiceControls.java), or record four seconds (the source CallAudio.java uses) and play
 * them back. Every answer the system gives is logged, because silent refusal is the usual one.
 */
final class Audio {
    static final int RATE = 16000;
    static final int FRAME = 320;
    private static boolean busy;

    private Audio() {}

    /** 440 Hz, on for 300 ms and off for 200 ms; at is the frame's first sample. */
    static void beep(short[] frame, long at) {
        for (int i = 0; i < frame.length; i++) {
            long n = at + i;
            frame[i] = n % (RATE / 2) < RATE * 3 / 10
                    ? (short) (8000 * Math.sin(2 * Math.PI * 440 * n / RATE)) : 0;
        }
    }

    static synchronized void run(Context app, String path, boolean record, Runnable done) {
        if (busy) {
            P.log(app, "S5", "still running the last test");
            if (done != null) {
                done.run();
            }
            return;
        }
        busy = true;
        String tag = path + (record ? " record" : " play");
        P.log(app, "S5", tag + ": start " + P.state(app));
        new Thread(() -> {
            try {
                short[] samples = record ? record(app, tag) : null;
                if (!record || samples != null) {
                    play(app, tag, samples);
                }
            } catch (RuntimeException e) {
                P.log(app, "S5", tag + ": FAILED " + e);
            } finally {
                synchronized (Audio.class) {
                    busy = false;
                }
                if (done != null) {
                    P.MAIN.post(done);
                }
            }
        }).start();
    }

    private static short[] record(Context app, String tag) {
        if (app.checkSelfPermission(Manifest.permission.RECORD_AUDIO)
                != PackageManager.PERMISSION_GRANTED) {
            P.log(app, "S5", tag + ": microphone permission missing, grant it first");
            return null;
        }
        int min = AudioRecord.getMinBufferSize(
                RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT);
        AudioRecord record = new AudioRecord.Builder()
                .setAudioSource(MediaRecorder.AudioSource.VOICE_COMMUNICATION)
                .setAudioFormat(new AudioFormat.Builder()
                        .setSampleRate(RATE)
                        .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                        .setChannelMask(AudioFormat.CHANNEL_IN_MONO)
                        .build())
                .setBufferSizeInBytes(Math.max(min, FRAME * 8))
                .build();
        short[] all = new short[RATE * 4];
        int at = 0;
        int peak = 0;
        String silenced = "unknown";
        try {
            record.startRecording();
            P.log(app, "S5", tag + ": speak now (4 s)");
            while (at < all.length) {
                int read = record.read(all, at, Math.min(FRAME, all.length - at));
                if (read <= 0) {
                    P.log(app, "S5", tag + ": read returned " + read);
                    break;
                }
                at += read;
                if (Build.VERSION.SDK_INT >= 29 && at >= RATE && silenced.equals("unknown")) {
                    AudioRecordingConfiguration now = record.getActiveRecordingConfiguration();
                    if (now != null) {
                        silenced = Boolean.toString(now.isClientSilenced());
                    }
                }
            }
        } finally {
            record.release();
        }
        for (int i = 0; i < at; i++) {
            peak = Math.max(peak, Math.abs((int) all[i]));
        }
        P.log(app, "S5", tag + ": " + at + " samples, peak " + peak + ", silenced by system: "
                + silenced + (peak == 0 ? " -> FAILED, only zeros" : " -> captured sound"));
        return all;
    }

    /** samples null: beeps. */
    private static void play(Context app, String tag, short[] samples) {
        AudioManager audio = app.getSystemService(AudioManager.class);
        AudioAttributes attributes = new AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_MEDIA)
                .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                .build();
        AudioFocusRequest focus = new AudioFocusRequest.Builder(
                AudioManager.AUDIOFOCUS_GAIN_TRANSIENT).setAudioAttributes(attributes).build();
        int granted = -1;
        try {
            granted = audio.requestAudioFocus(focus);
            P.log(app, "S5", tag + ": audio focus "
                    + (granted == AudioManager.AUDIOFOCUS_REQUEST_GRANTED ? "granted"
                            : "REFUSED (" + granted + ")"));
        } catch (RuntimeException e) {
            // set-enable-hardening throw.
            P.log(app, "S5", tag + ": audio focus THREW " + e);
        }
        AudioTrack track = new AudioTrack.Builder()
                .setAudioAttributes(attributes)
                .setAudioFormat(new AudioFormat.Builder()
                        .setSampleRate(RATE)
                        .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                        .setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
                        .build())
                .setBufferSizeInBytes(Math.max(AudioTrack.getMinBufferSize(RATE,
                        AudioFormat.CHANNEL_OUT_MONO, AudioFormat.ENCODING_PCM_16BIT), FRAME * 4))
                .build();
        try {
            track.play();
            int total = samples == null ? RATE * 3 : samples.length;
            short[] frame = new short[FRAME];
            int written = 0;
            for (int at = 0; at + FRAME <= total; at += FRAME) {
                if (samples == null) {
                    beep(frame, at);
                } else {
                    System.arraycopy(samples, at, frame, 0, FRAME);
                }
                int n = track.write(frame, 0, FRAME);
                if (n < 0) {
                    P.log(app, "S5", tag + ": write returned " + n + " -> FAILED, refused");
                    return;
                }
                written += n;
            }
            P.log(app, "S5", tag + ": wrote " + written + " samples, played head "
                    + track.getPlaybackHeadPosition() + ". DID YOU HEAR IT? Note yes or no.");
        } finally {
            track.release();
            if (granted == AudioManager.AUDIOFOCUS_REQUEST_GRANTED) {
                audio.abandonAudioFocusRequest(focus);
            }
        }
    }
}
