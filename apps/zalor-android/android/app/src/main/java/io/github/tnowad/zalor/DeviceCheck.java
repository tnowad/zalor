package io.github.tnowad.zalor;

import android.app.Activity;
import android.app.AlarmManager;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.RemoteInput;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.hardware.biometrics.BiometricPrompt;
import android.media.AudioDeviceInfo;
import android.media.AudioManager;
import android.os.Build;
import android.os.CancellationSignal;
import android.os.SystemClock;

/**
 * The parts of "Check this device" that only Java can do (apps/zalor-android/src/check.rs). The
 * words come from Rust. What is typed into the test reply is not read.
 */
public final class DeviceCheck extends BroadcastReceiver {
    private static final String BUTTON = "io.github.tnowad.zalor.check_button";
    private static final String REPLY = "io.github.tnowad.zalor.check_reply";
    private static final String DUE = "io.github.tnowad.zalor.check_due";
    private static final String CHANNEL = "device_check";
    private static final String PREFS = "device_check";
    private static final String KEY_REPLY = "reply";
    private static final int ID_BUTTONS = 9001;
    private static final int ID_ALARM = 9002;
    private static final long ALARM_MS = 60_000;

    private Activity activity;
    /** -1 until the fingerprint prompt has ended, then 0 or 1. */
    private volatile int finger = -1;

    /** For the system, which starts the receiver. */
    public DeviceCheck() {}

    DeviceCheck(Activity activity) {
        this.activity = activity;
    }

    public String system() {
        return Build.MANUFACTURER + " " + Build.MODEL + ", Android " + Build.VERSION.RELEASE
                + " (API " + Build.VERSION.SDK_INT + ")";
    }

    /** {@code part}: 0 a camera, 1 a fingerprint reader, 2 a Bluetooth headset connected now. */
    public boolean has(int part) {
        PackageManager packages = activity.getPackageManager();
        if (part == 0) {
            return packages.hasSystemFeature(PackageManager.FEATURE_CAMERA_ANY);
        }
        if (part == 1) {
            return Build.VERSION.SDK_INT >= 28
                    && packages.hasSystemFeature(PackageManager.FEATURE_FINGERPRINT);
        }
        AudioManager audio = activity.getSystemService(AudioManager.class);
        for (AudioDeviceInfo device : audio.getDevices(AudioManager.GET_DEVICES_OUTPUTS)) {
            int type = device.getType();
            if (type == AudioDeviceInfo.TYPE_BLUETOOTH_A2DP
                    || type == AudioDeviceInfo.TYPE_BLUETOOTH_SCO
                    || (Build.VERSION.SDK_INT >= 31
                            && type == AudioDeviceInfo.TYPE_BLE_HEADSET)) {
                return true;
            }
        }
        return false;
    }

    /** False: the system shows nothing of the app. */
    public boolean post(String title, String text, String button, String reply) {
        preferences(activity).edit().remove("button").remove("reply").apply();
        NotificationManager manager = channel(activity, title);
        if (!manager.areNotificationsEnabled()) {
            return false;
        }
        RemoteInput input = new RemoteInput.Builder(KEY_REPLY).setLabel(reply).build();
        // The system writes the reply into the intent, so this one may not be immutable.
        int mutable = Build.VERSION.SDK_INT >= 31 ? PendingIntent.FLAG_MUTABLE : 0;
        Notification notification = builder(activity, title, text)
                .addAction(new Notification.Action.Builder(
                                null, button, pending(activity, BUTTON, 0))
                        .build())
                .addAction(new Notification.Action.Builder(
                                null, reply, pending(activity, REPLY, mutable))
                        .addRemoteInput(input)
                        .build())
                .build();
        manager.notify(ID_BUTTONS, notification);
        return true;
    }

    /** An inexact alarm, as the reminders use: no permission, and it may be a little late. */
    public boolean alarm(String title, String text) {
        NotificationManager manager = channel(activity, title);
        if (!manager.areNotificationsEnabled()) {
            return false;
        }
        long due = SystemClock.elapsedRealtime() + ALARM_MS;
        preferences(activity).edit()
                .remove("late")
                .putLong("due", due)
                .putString("title", title)
                .putString("text", text)
                .apply();
        activity.getSystemService(AlarmManager.class).setAndAllowWhileIdle(
                AlarmManager.ELAPSED_REALTIME_WAKEUP, due,
                pending(activity, DUE, PendingIntent.FLAG_IMMUTABLE));
        return true;
    }

    /** Button, reply (0 or 1), the alarm's seconds late or -1, the fingerprint or -1. */
    public long[] answers() {
        SharedPreferences kept = preferences(activity);
        return new long[] {
            kept.getBoolean("button", false) ? 1 : 0,
            kept.getBoolean("reply", false) ? 1 : 0,
            kept.getLong("late", -1),
            finger
        };
    }

    public void askFinger(String title, String cancel) {
        finger = -1;
        if (Build.VERSION.SDK_INT < 28) {
            return;
        }
        activity.runOnUiThread(() -> {
            BiometricPrompt prompt = new BiometricPrompt.Builder(activity)
                    .setTitle(title)
                    .setNegativeButton(
                            cancel, activity.getMainExecutor(), (dialog, which) -> finger = 0)
                    .build();
            prompt.authenticate(new CancellationSignal(), activity.getMainExecutor(),
                    new BiometricPrompt.AuthenticationCallback() {
                        @Override
                        public void onAuthenticationSucceeded(
                                BiometricPrompt.AuthenticationResult result) {
                            finger = 1;
                        }

                        @Override
                        public void onAuthenticationError(int code, CharSequence why) {
                            finger = 0;
                        }
                    });
        });
    }

    public void reset() {
        preferences(activity).edit().clear().apply();
        finger = -1;
        activity.getSystemService(AlarmManager.class)
                .cancel(pending(activity, DUE, PendingIntent.FLAG_IMMUTABLE));
        NotificationManager manager = activity.getSystemService(NotificationManager.class);
        manager.cancel(ID_BUTTONS);
        manager.cancel(ID_ALARM);
    }

    public void share(String words) {
        Intent send = new Intent(Intent.ACTION_SEND)
                .setType("text/plain")
                .putExtra(Intent.EXTRA_TEXT, words);
        activity.runOnUiThread(() -> activity.startActivity(Intent.createChooser(send, null)));
    }

    @Override
    public void onReceive(Context context, Intent intent) {
        String action = intent == null ? null : intent.getAction();
        NotificationManager manager = context.getSystemService(NotificationManager.class);
        SharedPreferences kept = preferences(context);
        if (BUTTON.equals(action)) {
            kept.edit().putBoolean("button", true).apply();
        } else if (REPLY.equals(action)) {
            kept.edit().putBoolean("reply", true).apply();
            // Ends the reply field's spinner.
            manager.cancel(ID_BUTTONS);
        } else if (DUE.equals(action)) {
            long due = kept.getLong("due", 0);
            if (due == 0) {
                return;
            }
            long late = Math.max(0, SystemClock.elapsedRealtime() - due) / 1000;
            kept.edit().putLong("late", late).remove("due").apply();
            String title = kept.getString("title", "zalor");
            channel(context, title);
            manager.notify(ID_ALARM,
                    builder(context, title, kept.getString("text", "")).build());
        }
    }

    private static SharedPreferences preferences(Context context) {
        return context.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
    }

    private static NotificationManager channel(Context context, String name) {
        NotificationManager manager = context.getSystemService(NotificationManager.class);
        manager.createNotificationChannel(
                new NotificationChannel(CHANNEL, name, NotificationManager.IMPORTANCE_HIGH));
        return manager;
    }

    private static Notification.Builder builder(Context context, String title, String text) {
        return new Notification.Builder(context, CHANNEL)
                .setSmallIcon(R.drawable.ic_notify)
                .setContentTitle(title)
                .setContentText(text)
                .setAutoCancel(true);
    }

    private static PendingIntent pending(Context context, String action, int flags) {
        Intent intent = new Intent(context, DeviceCheck.class).setAction(action);
        return PendingIntent.getBroadcast(
                context, 0, intent, PendingIntent.FLAG_UPDATE_CURRENT | flags);
    }
}
