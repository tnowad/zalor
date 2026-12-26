package io.github.tnowad.zalor;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.service.notification.StatusBarNotification;

/**
 * The one notification that says zalor no longer receives messages: the server ended the
 * session, or the connection was taken over, and zalor is not in front to say it itself
 * (apps/zalor-android/src/runtime.rs). It names no account and no chat, stays when the process
 * ends, and goes when zalor is opened. A sign-out and "Disconnect" post nothing.
 */
public final class StoppedNotice {
    static final int ID = 8;
    private static final String CHANNEL = "stopped";

    /** Guarded by the class, as are the rest. */
    private static boolean front;
    private static String channel;
    private static String title;
    private static String text;
    /** Posted once since it became true: opening zalor or dismissing it is the answer. */
    private static boolean told;

    private final Context context;

    StoppedNotice(Context at) {
        context = at.getApplicationContext();
    }

    /** From Rust. {@code ending}: the process is about to end, whatever is in front. */
    public void say(String channelName, String heading, String words, boolean ending) {
        synchronized (StoppedNotice.class) {
            channel = channelName;
            title = heading;
            text = words;
            if (ending || !front) {
                post(context);
            }
        }
    }

    /** From Rust: messages arrive again, or there is an account to sign in to no more. */
    public void withdraw() {
        synchronized (StoppedNotice.class) {
            title = null;
            told = false;
            context.getSystemService(NotificationManager.class).cancel(ID);
        }
    }

    /** zalor's window came into view, or left it. */
    static synchronized void shown(Context at, boolean now) {
        front = now;
        if (now) {
            at.getSystemService(NotificationManager.class).cancel(ID);
        } else if (title != null) {
            post(at.getApplicationContext());
        }
    }

    /** Every notification but this one, which is still true when the others are stale. */
    static void cancelOthers(NotificationManager manager) {
        for (StatusBarNotification posted : manager.getActiveNotifications()) {
            if (posted.getId() != ID) {
                manager.cancel(posted.getTag(), posted.getId());
            }
        }
    }

    private static void post(Context context) {
        if (told) {
            return;
        }
        told = true;
        NotificationManager manager = context.getSystemService(NotificationManager.class);
        manager.createNotificationChannel(new NotificationChannel(
                CHANNEL, channel, NotificationManager.IMPORTANCE_DEFAULT));
        Notification.Builder notification = new Notification.Builder(context, CHANNEL)
                .setSmallIcon(R.drawable.ic_notify)
                .setContentTitle(title)
                .setContentText(text)
                .setStyle(new Notification.BigTextStyle().bigText(text))
                .setCategory(Notification.CATEGORY_STATUS)
                .setAutoCancel(true);
        Intent open = context.getPackageManager()
                .getLaunchIntentForPackage(context.getPackageName());
        if (open != null) {
            notification.setContentIntent(PendingIntent.getActivity(context, ID, open,
                    PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT));
        }
        manager.notify(ID, notification.build());
    }
}
