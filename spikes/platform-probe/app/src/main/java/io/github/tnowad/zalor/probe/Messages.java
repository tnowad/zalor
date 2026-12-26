package io.github.tnowad.zalor.probe;

import android.app.KeyguardManager;
import android.app.Notification;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Person;
import android.app.RemoteInput;
import android.content.Context;
import android.content.Intent;
import android.os.Build;
import android.os.Bundle;

import java.util.ArrayList;
import java.util.List;

/** The S8 notifications, built with the framework as Notify.java builds zalor's. */
final class Messages {
    static final String[] NAMES = {
        "A: car-ready, unlock required",
        "B: car-ready, no unlock",
        "C: as zalor posts today",
    };
    static final String REPLY = "reply";
    static final String READ = "read";
    static final String VARIANT = "variant";
    private static final String KEY = "reply";

    /** Replies typed per variant, this process only. */
    private static final List<List<String>> SENT = new ArrayList<>();

    static {
        for (int i = 0; i < NAMES.length; i++) {
            SENT.add(new ArrayList<>());
        }
    }

    private Messages() {}

    static void post(Context c, int variant, boolean alert) {
        P.channels(c);
        CharSequence name = "Test Friend " + NAMES[variant].charAt(0);
        Notification.MessagingStyle style;
        Person friend = null;
        if (Build.VERSION.SDK_INT >= 28) {
            friend = new Person.Builder().setName(name).setKey("friend" + variant).build();
            style = new Notification.MessagingStyle(
                    new Person.Builder().setName("Me").setKey("me").build());
            style.addMessage("Test message " + NAMES[variant], System.currentTimeMillis(), friend);
            for (String text : SENT.get(variant)) {
                style.addMessage(text, System.currentTimeMillis(), (Person) null);
            }
        } else {
            style = new Notification.MessagingStyle("Me");
            style.addMessage("Test message " + NAMES[variant], System.currentTimeMillis(), name);
        }
        // Mutable: the system writes the typed reply into it. The intent is explicit.
        Notification.Action.Builder reply = new Notification.Action.Builder(
                null, "Reply", action(c, REPLY, variant, true))
                .addRemoteInput(new RemoteInput.Builder(KEY).setLabel("Reply").build());
        Notification.Action.Builder read = new Notification.Action.Builder(
                null, "Mark read", action(c, READ, variant, false));
        boolean carReady = variant < 2;
        if (carReady) {
            // androidx's key; it reads as true when absent, and Android Auto wants false.
            Bundle quiet = new Bundle();
            quiet.putBoolean("android.support.action.showsUserInterface", false);
            reply.addExtras(quiet);
            read.addExtras(quiet);
            if (Build.VERSION.SDK_INT >= 28) {
                reply.setSemanticAction(Notification.Action.SEMANTIC_ACTION_REPLY);
                read.setSemanticAction(Notification.Action.SEMANTIC_ACTION_MARK_AS_READ);
            }
        }
        if (Build.VERSION.SDK_INT >= 31 && variant != 1) {
            reply.setAuthenticationRequired(true);
            read.setAuthenticationRequired(true);
        }
        Notification n = new Notification.Builder(c, P.CH_MESSAGE)
                .setSmallIcon(R.drawable.ic_probe)
                .setStyle(style)
                .setCategory(Notification.CATEGORY_MESSAGE)
                .setOnlyAlertOnce(!alert)
                .addAction(reply.build())
                .addAction(read.build())
                .build();
        c.getSystemService(NotificationManager.class).notify(100 + variant, n);
        P.log(c, "S8", "posted " + NAMES[variant]);
    }

    private static PendingIntent action(Context c, String action, int variant, boolean mutable) {
        int flags = PendingIntent.FLAG_UPDATE_CURRENT;
        if (mutable) {
            flags |= Build.VERSION.SDK_INT >= 31 ? PendingIntent.FLAG_MUTABLE : 0;
        } else {
            flags |= PendingIntent.FLAG_IMMUTABLE;
        }
        return PendingIntent.getBroadcast(c, variant, new Intent(c, ActionReceiver.class)
                .setAction(action).putExtra(VARIANT, variant), flags);
    }

    static void received(Context c, Intent intent) {
        int variant = intent.getIntExtra(VARIANT, 0);
        String locked = c.getSystemService(KeyguardManager.class).isDeviceLocked()
                ? "device locked" : "device unlocked";
        if (READ.equals(intent.getAction())) {
            P.log(c, "S8", "MARK READ arrived, " + NAMES[variant] + ", " + locked);
            c.getSystemService(NotificationManager.class).cancel(100 + variant);
            return;
        }
        Bundle results = RemoteInput.getResultsFromIntent(intent);
        CharSequence text = results == null ? null : results.getCharSequence(KEY);
        String source = Build.VERSION.SDK_INT >= 28
                ? ", source " + RemoteInput.getResultsSource(intent) : "";
        P.log(c, "S8", "REPLY arrived, " + NAMES[variant] + ", " + locked + source + ", text: "
                + text);
        if (text != null) {
            SENT.get(variant).add(text.toString());
        }
        post(c, variant, false);
    }
}
