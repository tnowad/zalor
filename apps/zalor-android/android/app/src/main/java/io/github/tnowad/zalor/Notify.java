package io.github.tnowad.zalor;

import android.Manifest;
import android.annotation.TargetApi;
import android.app.Activity;
import android.content.ActivityNotFoundException;
import android.app.Application;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Person;
import android.app.RemoteInput;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.content.pm.ServiceInfo;
import android.graphics.Bitmap;
import android.graphics.drawable.Icon;
import android.media.AudioAttributes;
import android.media.RingtoneManager;
import android.net.ConnectivityManager;
import android.net.Network;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.PowerManager;
import android.provider.Settings;
import android.service.notification.StatusBarNotification;

import java.util.Map;
import java.util.UUID;
import java.util.concurrent.ConcurrentHashMap;

/**
 * Notifications, the background service and what the system says about the app and the network.
 * One instance per process. Rust (src/notify.rs) decides what to show and calls in from its own
 * threads; nothing here logs, so no message text reaches logcat.
 */
public final class Notify implements Application.ActivityLifecycleCallbacks {
    static final String EXTRA_CONV = "io.github.tnowad.zalor.conv";
    static final String KEY_REPLY = "reply";
    static final String ACTION_REPLY = "reply";
    static final String ACTION_READ = "read";
    static final String ACTION_DISMISS = "dismiss";
    static final String ACTION_DECLINE = "decline";
    static final String EXTRA_CALL = "io.github.tnowad.zalor.call";
    private static final String EXTRA_ANSWER = "io.github.tnowad.zalor.answer";
    private static final String EXTRA_TOKEN = "io.github.tnowad.zalor.token";

    private static final String CHANNEL_MESSAGES = "messages";
    private static final String CHANNEL_QUIET = "messages_silent";
    /** By kind: one-to-one, groups, mentions, the rest (mobile_notify::Channel). */
    private static final String[] MESSAGE_CHANNELS =
            {CHANNEL_MESSAGES, "groups", "mentions", "other"};
    private static final String CHANNEL_CALLS = "calls";
    static final String CHANNEL_SERVICE = "background";
    private static final String CHANNEL_BACKUP = "backup";
    private static final String GROUP = "messages";
    private static final int ID_MESSAGE = 1;
    private static final int ID_SUMMARY = 2;
    private static final int ID_CALL = 3;
    static final int ID_SERVICE = 4;
    static final int ID_CALL_SERVICE = 5;
    private static final int ID_BACKUP = 6;
    private static final long RING_MS = 60_000;

    private static Notify instance;

    private final Map<String, Shown> lines = new ConcurrentHashMap<>();

    private final Context context;
    private final NotificationManager manager;
    private Activity activity;
    private boolean resumed;
    private boolean serviceWanted;
    private boolean serviceRunning;
    private boolean serviceForeground;
    private boolean permissionWanted;
    /** The wish comes from the user turning delivery on. */
    private boolean permissionAgain;
    private boolean callWanted;
    private boolean callRunning;
    private boolean callForeground;
    /** The service types the running call service was started for. */
    private int callTypes;

    // Set by configure(), in the app's language.
    private String readLabel = "";
    private String replyLabel = "";
    private String replyHint = "";
    private String publicText = "";
    private String you = "";
    String serviceText = "";
    private String failedText;
    private String declineLabel;
    private String acceptLabel;
    String inCallText;

    private static native void nativeAttach(Notify notify);
    private static native void nativeForeground(boolean foreground);
    private static native void nativeOpen(String conv);
    private static native void nativeAnswer(int callId);
    static native boolean nativeReply(String conv, String text);
    static native boolean nativeMarkRead(String conv);
    static native void nativeDismissed(String conv);
    static native void nativeDecline(int callId);
    private static native void nativeNetworkAvailable(long network);
    private static native void nativeNetworkLost(long network);
    private static native void nativeWoke();

    private Notify(Context context) {
        this.context = context.getApplicationContext();
        manager = this.context.getSystemService(NotificationManager.class);
        // Until configure() gives them in the app's language.
        failedText = context.getString(R.string.notify_failed);
        declineLabel = context.getString(R.string.notify_decline);
        acceptLabel = context.getString(R.string.notify_accept);
        inCallText = context.getString(R.string.notify_in_call);
    }

    /** Null in a process the activity never started: the native library is not loaded then. */
    static synchronized Notify get() {
        return instance;
    }

    static synchronized void attach(Activity activity, boolean freshStart) {
        boolean first = instance == null;
        if (first) {
            instance = new Notify(activity);
            // What a previous process left behind cannot be replied to any more.
            instance.manager.cancelAll();
        }
        instance.activity = activity;
        // Once: the activities come and go, this stays.
        if (first) {
            activity.getApplication().registerActivityLifecycleCallbacks(instance);
        }
        nativeAttach(instance);
        if (first) {
            instance.watchSystem();
        }
        // A restored activity still holds the intent it was first started with.
        if (freshStart) {
            open(activity.getIntent());
        }
    }

    /**
     * A tap on a notification, or its Accept button. The activity is exported (it is the
     * launcher's), so any app can send it these extras: only an intent carrying our own token
     * counts, which would otherwise let it send a read receipt or answer a call. Reopening from
     * the recent apps repeats the old intent and does nothing.
     */
    static void open(Intent intent) {
        Notify notify = get();
        if (notify == null || intent == null
                || (intent.getFlags() & Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY) != 0) {
            return;
        }
        String conv;
        boolean answer;
        boolean ours;
        int callId;
        // Another app's extras may hold what cannot be unpacked, which throws.
        try {
            conv = intent.getStringExtra(EXTRA_CONV);
            answer = intent.hasExtra(EXTRA_ANSWER);
            if (conv == null && !answer) {
                return;
            }
            ours = token(notify.preferences()).equals(intent.getStringExtra(EXTRA_TOKEN));
            callId = intent.getIntExtra(EXTRA_ANSWER, 0);
            intent.removeExtra(EXTRA_CONV);
            intent.removeExtra(EXTRA_ANSWER);
        } catch (RuntimeException e) {
            return;
        }
        if (ours && conv != null) {
            nativeOpen(conv);
        }
        if (ours && answer) {
            nativeAnswer(callId);
        }
    }

    /** Random, kept in the app's private preferences so that a tap still works after a restart. */
    private static synchronized String token(SharedPreferences preferences) {
        String token = preferences.getString("token", null);
        if (token == null) {
            token = UUID.randomUUID().toString();
            preferences.edit().putString("token", token).apply();
        }
        return token;
    }

    private void watchSystem() {
        context.getSystemService(ConnectivityManager.class)
                .registerDefaultNetworkCallback(new ConnectivityManager.NetworkCallback() {
                    @Override
                    public void onAvailable(Network network) {
                        nativeNetworkAvailable(network.getNetworkHandle());
                    }

                    @Override
                    public void onLost(Network network) {
                        nativeNetworkLost(network.getNetworkHandle());
                    }
                });
        PowerManager power = context.getSystemService(PowerManager.class);
        context.registerReceiver(new BroadcastReceiver() {
            @Override
            public void onReceive(Context c, Intent intent) {
                if (!power.isDeviceIdleMode()) {
                    nativeWoke();
                }
            }
        }, new IntentFilter(PowerManager.ACTION_DEVICE_IDLE_MODE_CHANGED));
    }

    // ---- called from Rust -----------------------------------------------------------------------

    /** labels: messages, quiet, calls, service channel; service text; read; reply; reply hint;
     *  lock-screen text; "you"; not sent; decline; answer; call in progress; the channels of
     *  groups, mentions and other notices. */
    public synchronized void configure(String[] labels) {
        serviceText = labels[4];
        readLabel = labels[5];
        replyLabel = labels[6];
        replyHint = labels[7];
        publicText = labels[8];
        you = labels[9];
        failedText = labels[10];
        declineLabel = labels[11];
        acceptLabel = labels[12];
        inCallText = labels[13];
        // The last four, whatever else the list grows.
        int n = labels.length;
        Permissions.setReasons(labels[n - 4], labels[n - 3], labels[n - 2], labels[n - 1]);

        NotificationChannel messages = new NotificationChannel(
                CHANNEL_MESSAGES, labels[0], NotificationManager.IMPORTANCE_HIGH);
        messages.enableVibration(true);
        for (int i = 1; i < MESSAGE_CHANNELS.length; i++) {
            NotificationChannel kind = new NotificationChannel(
                    MESSAGE_CHANNELS[i], labels[13 + i], NotificationManager.IMPORTANCE_HIGH);
            kind.enableVibration(true);
            manager.createNotificationChannel(kind);
        }
        NotificationChannel quiet = new NotificationChannel(
                CHANNEL_QUIET, labels[1], NotificationManager.IMPORTANCE_DEFAULT);
        quiet.setSound(null, null);
        NotificationChannel calls = new NotificationChannel(
                CHANNEL_CALLS, labels[2], NotificationManager.IMPORTANCE_HIGH);
        Uri ring = RingtoneManager.getDefaultUri(RingtoneManager.TYPE_RINGTONE);
        calls.setSound(ring, new AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_NOTIFICATION_RINGTONE)
                .build());
        calls.enableVibration(true);
        NotificationChannel service = new NotificationChannel(
                CHANNEL_SERVICE, labels[3], NotificationManager.IMPORTANCE_LOW);
        service.setShowBadge(false);
        manager.createNotificationChannel(messages);
        manager.createNotificationChannel(quiet);
        manager.createNotificationChannel(calls);
        manager.createNotificationChannel(service);
        syncService();
        syncCallService();
    }

    /**
     * channel: an index of MESSAGE_CHANNELS. named: the chat is named and its text shown.
     * timeout: milliseconds until all of it has disappeared, or 0.
     */
    public void show(String conv, String title, boolean group, String[] senders, String[] texts,
            long[] times, boolean actions, boolean alert, boolean silent, int channel,
            String avatar, boolean named, long timeout) {
        Bitmap picture = avatar.isEmpty() ? null : Shortcuts.picture(avatar);
        Notification.MessagingStyle style;
        if (Build.VERSION.SDK_INT >= 28) {
            style = new Notification.MessagingStyle(new Person.Builder().setName(you).build());
            style.setGroupConversation(group);
        } else {
            style = new Notification.MessagingStyle(you);
        }
        if (group) {
            style.setConversationTitle(title);
        }
        for (int i = 0; i < texts.length; i++) {
            if (Build.VERSION.SDK_INT >= 28) {
                Person.Builder sender = new Person.Builder().setName(senders[i]);
                // A group's picture is the group's, not the sender's.
                if (picture != null && !group) {
                    sender.setIcon(Icon.createWithAdaptiveBitmap(picture));
                }
                style.addMessage(new Notification.MessagingStyle.Message(
                        texts[i], times[i], sender.build()));
            } else {
                style.addMessage(texts[i], times[i], senders[i]);
            }
        }
        Notification.Builder builder =
                base(silent ? CHANNEL_QUIET : MESSAGE_CHANNELS[channel])
                .setStyle(style)
                .setContentTitle(title)
                .setContentText(texts[texts.length - 1])
                .setCategory(Notification.CATEGORY_MESSAGE)
                .setGroup(GROUP)
                .setAutoCancel(true)
                .setOnlyAlertOnce(!alert)
                .setContentIntent(openIntent(conv))
                .setDeleteIntent(broadcast(ACTION_DISMISS, conv, false));
        if (picture != null) {
            builder.setLargeIcon(Icon.createWithAdaptiveBitmap(picture));
        }
        if (timeout > 0) {
            builder.setTimeoutAfter(timeout);
        }
        if (named) {
            lines.put(conv, new Shown(title, senders, texts));
        } else {
            lines.remove(conv);
        }
        // A chat with a shortcut is a "conversation" to the system, and may bubble. With an
        // app lock neither is offered: a bubble would show the chat without the passcode.
        if (named && Build.VERSION.SDK_INT >= 30 && !Guard.locks(context)) {
            Shortcuts.push(context, conv, title, picture);
            builder.setShortcutId(conv);
            builder.setBubbleMetadata(bubble(conv, title, picture));
        }
        if (actions) {
            RemoteInput input = new RemoteInput.Builder(KEY_REPLY).setLabel(replyHint).build();
            // Mutable: the system writes the typed reply into it. The intent is explicit.
            Notification.Action.Builder reply = new Notification.Action.Builder(
                    null, replyLabel, broadcast(ACTION_REPLY, conv, true))
                    .addRemoteInput(input);
            Notification.Action.Builder read = new Notification.Action.Builder(
                    null, readLabel, broadcast(ACTION_READ, conv, false));
            if (Build.VERSION.SDK_INT >= 31) {
                reply.setAuthenticationRequired(true);
                read.setAuthenticationRequired(true);
            }
            builder.addAction(reply.build()).addAction(read.build());
        }
        manager.notify(conv, ID_MESSAGE, builder.build());
        spikeShown(texts, alert, silent);
        Notification summary = base(CHANNEL_QUIET)
                .setGroup(GROUP)
                .setGroupSummary(true)
                .setGroupAlertBehavior(Notification.GROUP_ALERT_CHILDREN)
                .setAutoCancel(true)
                .setContentIntent(openIntent(null))
                .build();
        manager.notify(ID_SUMMARY, summary);
        BubbleActivity.changed(conv);
    }

    private final java.util.Set<String> spikeSeen = new java.util.HashSet<>();

    /** Spike S4: when each scheduled message ("spike TAG @DUE") reached a notification. */
    private synchronized void spikeShown(String[] texts, boolean alert, boolean silent) {
        for (String line : texts) {
            int at = line.indexOf("spike ");
            int due = line.lastIndexOf('@');
            if (at < 0 || due < at || !spikeSeen.add(line)) {
                continue;
            }
            long wanted;
            try {
                wanted = Long.parseLong(line.substring(due + 1).trim());
            } catch (NumberFormatException e) {
                continue;
            }
            SpikeLog.add(context, "NOTIFIED " + line.substring(at + 6, due).trim() + " due="
                    + wanted + " late=" + (System.currentTimeMillis() - wanted) / 1000
                    + "s alert=" + alert + " silent=" + silent
                    + " allowed=" + manager.areNotificationsEnabled()
                    + " " + SpikeAlarm.state(context));
        }
    }

    @TargetApi(30)
    private Notification.BubbleMetadata bubble(String conv, String title, Bitmap picture) {
        Intent intent = new Intent(context, BubbleActivity.class)
                .setData(Uri.fromParts("zalor-conv", conv, null))
                .putExtra(EXTRA_CONV, conv);
        // Mutable: the system adds to a bubble's intent. It is explicit and not exported.
        PendingIntent open = PendingIntent.getActivity(context, 0, intent,
                PendingIntent.FLAG_UPDATE_CURRENT
                        | (Build.VERSION.SDK_INT >= 31 ? PendingIntent.FLAG_MUTABLE : 0));
        Icon icon = picture != null ? Icon.createWithAdaptiveBitmap(picture)
                : Icon.createWithResource(context, R.mipmap.ic_launcher);
        return new Notification.BubbleMetadata.Builder(open, icon)
                .setDesiredHeight(600)
                .build();
    }

    /** What the notification of a chat shows now, for its bubble. */
    static final class Shown {
        final String title;
        final String[] senders;
        final String[] texts;

        Shown(String title, String[] senders, String[] texts) {
            this.title = title;
            this.senders = senders;
            this.texts = texts;
        }
    }

    Shown shown(String conv) {
        return lines.get(conv);
    }

    String replyLabel() {
        return replyLabel;
    }

    String you() {
        return you;
    }

    String failedText() {
        return failedText;
    }

    public void cancel(String conv) {
        // Cancelling takes the bubble with it, under the user's eyes.
        if (BubbleActivity.isOpen(conv)) {
            return;
        }
        lines.remove(conv);
        manager.cancel(conv, ID_MESSAGE);
        // The group's summary goes with its last conversation.
        for (StatusBarNotification shown : manager.getActiveNotifications()) {
            if (shown.getId() == ID_MESSAGE && !conv.equals(shown.getTag())) {
                return;
            }
        }
        manager.cancel(ID_SUMMARY);
    }

    /** Nothing of the chat's notification is left: it goes, and its bubble with it. */
    public void gone(String conv) {
        BubbleActivity.close(conv);
        cancel(conv);
    }

    public void cancelAll() {
        lines.clear();
        BubbleActivity.closeAll();
        manager.cancelAll();
    }

    /** The reply or "mark as read" did not reach the model: say so where the user typed it. */
    void failed(String conv) {
        Notification failed = base(CHANNEL_QUIET)
                .setContentTitle("zalor")
                .setContentText(failedText)
                .setAutoCancel(true)
                .setContentIntent(openIntent(conv))
                .build();
        manager.notify(conv, ID_MESSAGE, failed);
    }

    /** Messages that wait for the user, by number only; an empty line takes it down. */
    void unsent(String line) {
        if (line.isEmpty()) {
            manager.cancel("unsent", ID_MESSAGE);
            return;
        }
        manager.notify("unsent", ID_MESSAGE, base(CHANNEL_QUIET)
                .setContentTitle("zalor")
                .setContentText(line)
                .setAutoCancel(true)
                .setContentIntent(openIntent(null))
                .build());
    }

    /** A reply typed into a notification that outlived its process. */
    static void replyLost(Context context, NotificationManager manager) {
        Intent open = new Intent(context, ZalorActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        manager.notify(ID_MESSAGE, new Notification.Builder(context, CHANNEL_QUIET)
                .setSmallIcon(R.drawable.ic_notify)
                .setContentTitle("zalor")
                .setContentText(context.getString(R.string.notify_failed))
                .setAutoCancel(true)
                .setContentIntent(PendingIntent.getActivity(context, 0, open,
                        PendingIntent.FLAG_IMMUTABLE))
                .build());
    }

    public void call(int id, String title, String text, boolean silent) {
        Notification.Builder builder = base(silent ? CHANNEL_QUIET : CHANNEL_CALLS)
                .setContentTitle(title)
                .setContentText(text)
                .setCategory(Notification.CATEGORY_CALL)
                .setOngoing(true)
                .setTimeoutAfter(RING_MS)
                .setContentIntent(openIntent(null));
        Intent decline = new Intent(context, NotificationActionReceiver.class)
                .setAction(ACTION_DECLINE)
                .putExtra(EXTRA_CALL, id);
        builder.addAction(new Notification.Action.Builder(null,
                declineLabel,
                PendingIntent.getBroadcast(context, id, decline,
                        PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT))
                .build());
        // Opens the app, which answers once it is in front: the microphone is only given there.
        Intent accept = new Intent(context, ZalorActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_SINGLE_TOP)
                .setData(Uri.fromParts("zalor-call", Integer.toString(id), null))
                .putExtra(EXTRA_ANSWER, id)
                .putExtra(EXTRA_TOKEN, token(preferences()));
        builder.addAction(new Notification.Action.Builder(null,
                acceptLabel,
                PendingIntent.getActivity(context, id, accept,
                        PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT))
                .build());
        Notification notification = builder.build();
        if (!silent) {
            // Rings until cancelled or timed out.
            notification.flags |= Notification.FLAG_INSISTENT;
        }
        manager.notify(ID_CALL, notification);
    }

    /** The call stopped ringing; missed is the line to leave behind, or empty. */
    public void callOver(String title, String missed) {
        manager.cancel(ID_CALL);
        if (!missed.isEmpty()) {
            manager.notify("missed", ID_CALL, base(CHANNEL_QUIET)
                    .setContentTitle(title)
                    .setContentText(missed)
                    .setCategory(Notification.CATEGORY_MISSED_CALL)
                    .setAutoCancel(true)
                    .setContentIntent(openIntent(null))
                    .build());
        }
    }

    /** What the widget and the launcher show (zalor_ui::home_view); names may be empty. */
    public void home(String account, String[] hidden, String headline, String[] unread,
            String[] unreadNames, int[] counts, String[] recent, String[] recentNames,
            String[] avatars) {
        SharedPreferences preferences = preferences();
        String before = preferences.getString("home_account", "");
        if (!account.equals(before)) {
            preferences.edit().putString("home_account", account).apply();
            // Another account, or none: the last one's chats stay nowhere.
            if (!before.isEmpty()) {
                cancelAll();
                Shortcuts.clear(context);
            }
        }
        for (String conv : hidden) {
            gone(conv);
        }
        Shortcuts.forget(context, hidden);
        ChatsWidget.update(context, headline, unread, unreadNames, counts);
        if (recent.length == 0) {
            Shortcuts.clear(context);
        } else {
            Shortcuts.set(context, recent, recentNames, avatars);
        }
    }

    /** An automatic backup failed. */
    public void backupFailed(String channelName, String text) {
        manager.createNotificationChannel(new NotificationChannel(
                CHANNEL_BACKUP, channelName, NotificationManager.IMPORTANCE_DEFAULT));
        manager.notify(ID_BACKUP, new Notification.Builder(context, CHANNEL_BACKUP)
                .setSmallIcon(R.drawable.ic_notify)
                .setContentTitle("zalor")
                .setContentText(text)
                .setAutoCancel(true)
                .setContentIntent(openIntent(null))
                .build());
    }

    public synchronized void service(boolean wanted) {
        serviceWanted = wanted;
        syncService();
    }

    /** The running call, for the picture-in-picture window and its buttons. */
    public void callState(boolean running, boolean muted, boolean video, boolean cameraOn) {
        CallPip.set(activity, running, muted, video, cameraOn);
    }

    public synchronized void callService(boolean wanted) {
        callWanted = wanted;
        syncCallService();
    }

    /** The foreground service types a call may use: those whose permission is held. */
    static int callServiceTypes(Context context) {
        int types = 0;
        if (context.checkSelfPermission(Manifest.permission.RECORD_AUDIO)
                == PackageManager.PERMISSION_GRANTED) {
            types |= ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE;
        }
        if (context.checkSelfPermission(Manifest.permission.CAMERA)
                == PackageManager.PERMISSION_GRANTED) {
            types |= ServiceInfo.FOREGROUND_SERVICE_TYPE_CAMERA;
        }
        return types;
    }

    private synchronized void syncCallService() {
        Intent intent = new Intent(context, CallService.class);
        int types = callWanted ? callServiceTypes(context) : 0;
        if (types != 0 && resumed && !serviceText.isEmpty()
                && (!callRunning || types != callTypes)) {
            // Android 14 gives these types only to an app in the foreground. A permission
            // granted mid-call restarts it with the new type, when its dialog closes.
            context.startForegroundService(intent);
            callRunning = true;
            callTypes = types;
        } else if (!callWanted && callRunning && callForeground) {
            context.stopService(intent);
            callRunning = false;
            callForeground = false;
        }
    }

    synchronized void callServiceStarted() {
        callRunning = true;
        callForeground = true;
        syncCallService();
    }

    synchronized void callServiceStopped() {
        callRunning = false;
        callForeground = false;
    }

    synchronized boolean resumed() {
        return resumed;
    }

    /** Asks for POST_NOTIFICATIONS (Android 13) once; again when the user turns delivery on. */
    public synchronized void askPermission(boolean again) {
        if (Build.VERSION.SDK_INT < 33) {
            return;
        }
        if (again) {
            preferences().edit().remove("asked").apply();
            permissionAgain = true;
        }
        permissionWanted = true;
        syncPermission();
    }

    /** Back on the chat list: leave without quitting. */
    public void background() {
        Activity a = activity;
        if (a != null) {
            a.runOnUiThread(() -> a.moveTaskToBack(true));
        }
    }

    // ---- helpers --------------------------------------------------------------------------------

    private Notification.Builder base(String channel) {
        Notification generic = new Notification.Builder(context, channel)
                .setSmallIcon(R.drawable.ic_notify)
                .setContentTitle("zalor")
                .setContentText(publicText)
                .build();
        // The lock screen shows names and text only if the user lets it show private content.
        // Ringing shows on the lock screen whatever the settings say: it is answered there.
        boolean secret = !CHANNEL_CALLS.equals(channel) && !Guard.onLockScreen(context);
        return new Notification.Builder(context, channel)
                .setSmallIcon(R.drawable.ic_notify)
                .setVisibility(secret
                        ? Notification.VISIBILITY_SECRET : Notification.VISIBILITY_PRIVATE)
                .setPublicVersion(generic);
    }

    /** An intent that opens a chat, carrying our token (see open). */
    static Intent openChat(Context context, String conv) {
        SharedPreferences preferences =
                context.getSharedPreferences("notify", Context.MODE_PRIVATE);
        return new Intent(context, ZalorActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_SINGLE_TOP)
                .setData(Uri.fromParts("zalor-conv", conv, null))
                .putExtra(EXTRA_CONV, conv)
                .putExtra(EXTRA_TOKEN, token(preferences));
    }

    PendingIntent openIntent(String conv) {
        Intent intent = new Intent(context, ZalorActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        if (conv != null) {
            // The data makes one PendingIntent per conversation.
            intent.setData(Uri.fromParts("zalor-conv", conv, null))
                    .putExtra(EXTRA_CONV, conv)
                    .putExtra(EXTRA_TOKEN, token(preferences()));
        }
        return PendingIntent.getActivity(context, 0, intent,
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
    }

    private PendingIntent broadcast(String action, String conv, boolean mutable) {
        Intent intent = new Intent(context, NotificationActionReceiver.class)
                .setAction(action)
                .setData(Uri.fromParts("zalor-conv", conv, null))
                .putExtra(EXTRA_CONV, conv);
        int flags = PendingIntent.FLAG_UPDATE_CURRENT;
        if (!mutable) {
            flags |= PendingIntent.FLAG_IMMUTABLE;
        } else if (Build.VERSION.SDK_INT >= 31) {
            flags |= PendingIntent.FLAG_MUTABLE;
        }
        return PendingIntent.getBroadcast(context, 0, intent, flags);
    }

    private synchronized void syncService() {
        Intent intent = new Intent(context, DeliveryService.class);
        if (serviceWanted && !serviceRunning && resumed && !serviceText.isEmpty()) {
            // Only from the foreground: Android 12 refuses a start from the background.
            context.startForegroundService(intent);
            serviceRunning = true;
        } else if (!serviceWanted && serviceRunning && serviceForeground) {
            // Not before the service is in the foreground: stopping a started one that never
            // called startForeground crashes the app.
            context.stopService(intent);
            serviceRunning = false;
            serviceForeground = false;
        }
    }

    synchronized void serviceStarted() {
        serviceRunning = true;
        serviceForeground = true;
        syncService();
    }

    synchronized void serviceStopped() {
        serviceRunning = false;
        serviceForeground = false;
    }

    private SharedPreferences preferences() {
        return context.getSharedPreferences("notify", Context.MODE_PRIVATE);
    }

    private synchronized void syncPermission() {
        Activity a = activity;
        if (Build.VERSION.SDK_INT < 33 || !permissionWanted || !resumed || a == null) {
            return;
        }
        permissionWanted = false;
        // The user's wish covers this one request, whether or not a question follows.
        boolean again = permissionAgain;
        permissionAgain = false;
        if (a.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS)
                == PackageManager.PERMISSION_GRANTED || preferences().getBoolean("asked", false)) {
            return;
        }
        preferences().edit().putBoolean("asked", true).apply();
        // Through the queue: the microphone or camera question may be up.
        Permissions.request(a, Manifest.permission.POST_NOTIFICATIONS, granted -> {
            // Refused for good, Android shows no question: the switch would seem to do nothing.
            if (!granted && again
                    && Permissions.blocked(a, Manifest.permission.POST_NOTIFICATIONS)) {
                openNotificationSettings(a);
            }
        });
    }

    private static void openNotificationSettings(Activity a) {
        Intent settings = new Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS)
                .putExtra(Settings.EXTRA_APP_PACKAGE, a.getPackageName());
        try {
            a.startActivity(settings);
        } catch (ActivityNotFoundException e) {
            // No such page on this phone.
        }
    }

    // ---- the activity's lifecycle ---------------------------------------------------------------

    @Override
    public void onActivityResumed(Activity a) {
        if (a instanceof SpikeLogActivity) {
            return;
        }
        synchronized (this) {
            activity = a;
            resumed = true;
        }
        nativeForeground(true);
        syncService();
        syncCallService();
        syncPermission();
    }

    @Override
    public void onActivityPaused(Activity a) {
        if (a instanceof SpikeLogActivity) {
            return;
        }
        synchronized (this) {
            resumed = false;
        }
        nativeForeground(false);
    }

    @Override
    public void onActivityDestroyed(Activity a) {
        synchronized (this) {
            if (activity == a) {
                activity = null;
            }
        }
    }

    @Override
    public void onActivityCreated(Activity a, Bundle state) {}

    @Override
    public void onActivityStarted(Activity a) {}

    @Override
    public void onActivityStopped(Activity a) {}

    @Override
    public void onActivitySaveInstanceState(Activity a, Bundle state) {}
}
