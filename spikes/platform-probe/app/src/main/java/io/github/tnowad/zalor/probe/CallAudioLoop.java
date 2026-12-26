package io.github.tnowad.zalor.probe;

import android.Manifest;
import android.content.Context;
import android.content.pm.PackageManager;
import android.media.AudioAttributes;
import android.media.AudioFormat;
import android.media.AudioRecord;
import android.media.AudioRecordingConfiguration;
import android.media.AudioTrack;
import android.media.MediaRecorder;
import android.os.Build;

/**
 * The call's own audio path, as CallAudio.java has it (16 kHz mono, voice communication), minus
 * mode, focus and routing: with Telecom those are the system's.
 */
final class CallAudioLoop {
    private volatile boolean running;
    private volatile boolean held;

    void start(Context app) {
        running = true;
        held = false;
        new Thread(() -> play(app)).start();
        new Thread(() -> record(app)).start();
    }

    void hold(boolean on) {
        held = on;
    }

    void stop() {
        running = false;
    }

    private static AudioFormat format(int channels) {
        return new AudioFormat.Builder()
                .setSampleRate(Audio.RATE)
                .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                .setChannelMask(channels)
                .build();
    }

    private void play(Context app) {
        try {
            AudioTrack track = new AudioTrack.Builder()
                    .setAudioAttributes(new AudioAttributes.Builder()
                            .setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION)
                            .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                            .build())
                    .setAudioFormat(format(AudioFormat.CHANNEL_OUT_MONO))
                    .setBufferSizeInBytes(Math.max(AudioTrack.getMinBufferSize(Audio.RATE,
                            AudioFormat.CHANNEL_OUT_MONO, AudioFormat.ENCODING_PCM_16BIT),
                            Audio.FRAME * 4))
                    .build();
            track.play();
            short[] frame = new short[Audio.FRAME];
            for (long at = 0; running; at += Audio.FRAME) {
                if (held) {
                    java.util.Arrays.fill(frame, (short) 0);
                } else {
                    Audio.beep(frame, at);
                }
                int n = track.write(frame, 0, Audio.FRAME);
                if (n < 0) {
                    P.log(app, "S7", "playback write returned " + n);
                    break;
                }
            }
            track.release();
        } catch (RuntimeException e) {
            P.log(app, "S7", "playback FAILED " + e);
        }
    }

    private void record(Context app) {
        if (app.checkSelfPermission(Manifest.permission.RECORD_AUDIO)
                != PackageManager.PERMISSION_GRANTED) {
            P.log(app, "S7", "microphone permission missing, grant it first");
            return;
        }
        AudioRecord record = null;
        try {
            record = new AudioRecord.Builder()
                    .setAudioSource(MediaRecorder.AudioSource.VOICE_COMMUNICATION)
                    .setAudioFormat(format(AudioFormat.CHANNEL_IN_MONO))
                    .setBufferSizeInBytes(Math.max(AudioRecord.getMinBufferSize(Audio.RATE,
                            AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT),
                            Audio.FRAME * 8))
                    .build();
            record.startRecording();
            short[] frame = new short[Audio.FRAME];
            int peak = 0;
            int samples = 0;
            while (running) {
                int read = record.read(frame, 0, Audio.FRAME);
                if (read < 0) {
                    P.log(app, "S7", "microphone read returned " + read);
                    break;
                }
                for (int i = 0; i < read; i++) {
                    peak = Math.max(peak, Math.abs((int) frame[i]));
                }
                samples += read;
                if (samples >= Audio.RATE * 3) {
                    String silenced = "unknown";
                    if (Build.VERSION.SDK_INT >= 29) {
                        AudioRecordingConfiguration now = record.getActiveRecordingConfiguration();
                        if (now != null) {
                            silenced = Boolean.toString(now.isClientSilenced());
                        }
                    }
                    P.log(app, "S7", "microphone peak " + peak + ", silenced by system: "
                            + silenced + (held ? ", held" : ""));
                    peak = 0;
                    samples = 0;
                }
            }
        } catch (RuntimeException e) {
            P.log(app, "S7", "microphone FAILED " + e);
        } finally {
            if (record != null) {
                record.release();
            }
        }
    }
}
