package io.github.tnowad.zalor;

import android.app.Activity;
import android.app.AlarmManager;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;

import java.util.ArrayList;
import java.util.List;
import java.util.TimeZone;

/**
 * The system's alarms for reminders due while zalor is not running. Only times are kept, never
 * what a reminder says, so the notification is the same words for all of them. The alarms are the
 * inexact kind, which needs no permission; they are set again after a restart of the phone and
 * when its clock or time zone is changed. Rust (src/alarms.rs) hands over the times still to
 * come; {@link AlarmTimes} does the sums.
 */
public final class ReminderAlarms extends BroadcastReceiver {
    private static final String ACTION_DUE = "io.github.tnowad.zalor.reminder_due";
    private static final String CHANNEL = "reminders";
    private static final String PREFS = "reminders";
    /** Most alarms set at once. */
    private static final int MOST = 64;
    private static final int ID_ALARM = 7;

    private Context context;

    /** For the system, which starts the receiver. */
    public ReminderAlarms() {}

    ReminderAlarms(Activity activity) {
        context = activity.getApplicationContext();
    }

    /**
     * Sets the alarms to {@code times} (Unix milliseconds, soonest first) and no others; an
     * empty list, as after signing out, leaves none and takes the notification down.
     * {@code locals}: the time of day meant by each, or {@link AlarmTimes#MOMENT}.
     * {@code said}: zalor has just said what was due itself.
     */
    public synchronized void update(long[] times, long[] locals, boolean said, String title,
            String text, String channel) {
        // A due time stays in the list until zalor has said it; one already told here is not
        // told again.
        long told = told(context);
        List<AlarmTimes> kept = new ArrayList<>();
        for (int i = 0; i < times.length && kept.size() < MOST; i++) {
            if (times[i] > told) {
                kept.add(new AlarmTimes(times[i], locals[i]));
            }
        }
        preferences(context).edit()
                .putString("times", AlarmTimes.write(kept))
                .putLong("told", told)
                .putString("title", title)
                .putString("text", text)
                .putString("channel", channel)
                .apply();
        set(context);
        if (said || times.length == 0) {
            context.getSystemService(NotificationManager.class).cancel(ID_ALARM);
        }
    }

    /** The system shows nothing of the app: switched off there, or never allowed. */
    public boolean blocked() {
        return !context.getSystemService(NotificationManager.class).areNotificationsEnabled();
    }

    @Override
    public void onReceive(Context context, Intent intent) {
        String action = intent == null ? null : intent.getAction();
        if (Intent.ACTION_TIME_CHANGED.equals(action)
                || Intent.ACTION_TIMEZONE_CHANGED.equals(action)) {
            // A time of day stays that time of day where the phone now is; a moment stays.
            List<AlarmTimes> moved = new ArrayList<>();
            TimeZone zone = TimeZone.getDefault();
            for (AlarmTimes alarm : times(preferences(context))) {
                moved.add(alarm.in(zone));
            }
            preferences(context).edit()
                    .putString("times", AlarmTimes.write(moved))
                    .putLong("told", told(context))
                    .apply();
            set(context);
            return;
        }
        boolean restarted = Intent.ACTION_BOOT_COMPLETED.equals(action)
                || Intent.ACTION_MY_PACKAGE_REPLACED.equals(action);
        if (!restarted && !ACTION_DUE.equals(action)) {
            return;
        }
        long now = System.currentTimeMillis();
        List<AlarmTimes> left = new ArrayList<>();
        boolean due = false;
        long told = told(context);
        for (AlarmTimes alarm : times(preferences(context))) {
            if (alarm.at <= now + AlarmTimes.EARLY_MS) {
                due = true;
                told = Math.max(told, alarm.at);
            } else {
                left.add(alarm);
            }
        }
        preferences(context).edit()
                .putString("times", AlarmTimes.write(left))
                .putLong("told", told)
                .apply();
        set(context);
        // Several missed while the phone was off are told once.
        if (due) {
            tell(context);
        }
    }

    /** Up to when times have been told, as the clock is now. */
    private static long told(Context context) {
        return AlarmTimes.told(preferences(context).getLong("told", 0),
                System.currentTimeMillis());
    }

    private static SharedPreferences preferences(Context context) {
        return context.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
    }

    private static List<AlarmTimes> times(SharedPreferences preferences) {
        return AlarmTimes.read(preferences.getString("times", ""));
    }

    private static PendingIntent alarm(Context context, int slot) {
        Intent intent = new Intent(context, ReminderAlarms.class).setAction(ACTION_DUE);
        return PendingIntent.getBroadcast(context, slot, intent,
                PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
    }

    private static void set(Context context) {
        AlarmManager alarms = context.getSystemService(AlarmManager.class);
        List<AlarmTimes> times = times(preferences(context));
        long now = System.currentTimeMillis();
        for (int slot = 0; slot < MOST; slot++) {
            if (slot < times.size()) {
                alarms.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP,
                        AlarmTimes.ringAt(times.get(slot).at, now), alarm(context, slot));
            } else {
                alarms.cancel(alarm(context, slot));
            }
        }
    }

    private static void tell(Context context) {
        SharedPreferences said = preferences(context);
        NotificationManager manager = context.getSystemService(NotificationManager.class);
        manager.createNotificationChannel(new NotificationChannel(CHANNEL,
                said.getString("channel", "zalor"), NotificationManager.IMPORTANCE_HIGH));
        Notification.Builder builder = new Notification.Builder(context, CHANNEL)
                .setSmallIcon(R.drawable.ic_notify)
                .setContentTitle(said.getString("title", "zalor"))
                .setContentText(said.getString("text", ""))
                .setCategory(Notification.CATEGORY_REMINDER)
                .setAutoCancel(true);
        Intent open = context.getPackageManager()
                .getLaunchIntentForPackage(context.getPackageName());
        if (open != null) {
            builder.setContentIntent(PendingIntent.getActivity(
                    context, ID_ALARM, open, PendingIntent.FLAG_IMMUTABLE));
        }
        // Without the permission to notify this does nothing.
        manager.notify(ID_ALARM, builder.build());
    }
}
