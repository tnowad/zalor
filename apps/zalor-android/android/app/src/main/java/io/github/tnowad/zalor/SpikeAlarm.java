package io.github.tnowad.zalor;

import android.app.AlarmManager;
import android.app.PendingIntent;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.net.Uri;
import android.os.Build;
import android.os.PowerManager;

/**
 * Spike S4: demo messages on a schedule. An alarm wakes the phone as a server's packet would, and
 * the surviving runtime has to turn it into a notification: it never starts a runtime itself.
 * Between the alarms, a thread of the process sends messages with nothing to wake it.
 */
public final class SpikeAlarm extends BroadcastReceiver {
    private static native boolean nativeDeliver(int number, long due);
    private static native void nativeStartTimers(long[] dues);

    /** count alarms every step ms from now, and a timer message halfway before each. */
    static void start(Context context, int count, long step) {
        AlarmManager alarms = context.getSystemService(AlarmManager.class);
        long now = System.currentTimeMillis();
        long[] timers = new long[count];
        boolean exact = Build.VERSION.SDK_INT < 31 || alarms.canScheduleExactAlarms();
        for (int i = 0; i < count; i++) {
            long due = now + step * (i + 1);
            timers[i] = due - step / 2;
            Intent intent = new Intent(context, SpikeAlarm.class)
                    .setData(Uri.parse("spike:" + (i + 1)))
                    .putExtra("number", i + 1)
                    .putExtra("due", due);
            PendingIntent fire = PendingIntent.getBroadcast(context, 0, intent,
                    PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
            if (exact) {
                alarms.setExactAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, due, fire);
            } else {
                alarms.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, due, fire);
            }
        }
        SpikeLog.add(context, "RUN START: " + count + " alarms every " + step / 1000
                + " s (exact=" + exact + "), " + count + " timer messages between them; "
                + state(context));
        nativeStartTimers(timers);
    }

    static String state(Context context) {
        PowerManager power = context.getSystemService(PowerManager.class);
        return "screen=" + (power.isInteractive() ? "on" : "off")
                + " doze=" + power.isDeviceIdleMode()
                + " batteryExempt="
                + power.isIgnoringBatteryOptimizations(context.getPackageName());
    }

    @Override
    public void onReceive(Context context, Intent intent) {
        int number = intent.getIntExtra("number", 0);
        long due = intent.getLongExtra("due", 0);
        String head = "alarm-" + number + " fired due=" + due + " late="
                + (System.currentTimeMillis() - due) / 1000 + "s " + state(context);
        // No Notify: this process was started for the alarm, so the one that held the
        // connection died. (Notify lives from the first activity to the end of the process.)
        if (Notify.get() == null) {
            SpikeLog.add(context, head + " MISSED: the runtime's process had died");
            return;
        }
        // Long enough for the message to reach the notification with the screen off.
        context.getSystemService(PowerManager.class)
                .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "zalor:spike")
                .acquire(10_000);
        SpikeLog.add(context, head + " sent=" + nativeDeliver(number, due));
    }
}
