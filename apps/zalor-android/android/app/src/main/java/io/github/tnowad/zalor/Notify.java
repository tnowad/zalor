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
import android.content.LocusId;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.drawable.Icon;
import android.net.ConnectivityManager;
import android.net.Network;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.PowerManager;
import android.provider.Settings;
import android.service.notification.StatusBarNotification;

import androidx.core.content.FileProvider;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.util.HashMap;
import java.util.Map;
import java.util.UUID;
import java.util.concurrent.ConcurrentHashMap;

/**
 * Notifications, the background service and what the system says about the app and the network.
 * One instance per process. Rust (src/notify/) decides what to show and calls in from its own
 * threads; nothing here logs, so no message text reaches logcat. Calls are {@link CallNotify}'s, the home
 * screen {@link HomeSurfaces}'.
 */
public final class Notify implements Application.ActivityLifecycleCallbacks {
    static final String EXTRA_CONV = "io.github.tnowad.zalor.conv";
    /** Whose chat a bubble is for. */
    static final String EXTRA_ACCOUNT = "io.github.tnowad.zalor.account";
    static final String KEY_REPLY = "reply";
    static final String ACTION_REPLY = "reply";
    static final String ACTION_READ = "read";
    static final String ACTION_DISMISS = "dismiss";
    static final String ACTION_MUTE = "mute";
    static final String ACTION_LIKE = "like";
    static final String ACTION_CANCEL_TRANSFERS = "cancel_transfers";
    static final String EXTRA_MSG = "io.github.tnowad.zalor.msg";
    /** Tells the car and the watch a button opens no screen (androidx's key). */
    private static final String NO_UI = "android.support.action.showsUserInterface";
    static final String EXTRA_TOKEN = "io.github.tnowad.zalor.token";

    private static final String CHANNEL_MESSAGES = "messages";
    static final String CHANNEL_QUIET = "messages_silent";
    /** By kind: one-to-one, groups, mentions, the rest, reactions, reminders (the order of
     *  mobile_notify::Channel). ReminderAlarms posts to "reminders" too. */
    private static final String[] MESSAGE_CHANNELS =
            {CHANNEL_MESSAGES, "groups", "mentions", "other", "reactions", "reminders"};
    static final String CHANNEL_SERVICE = "background";
    private static final String CHANNEL_BACKUP = "backup";
    private static final String GROUP = "messages";
    private static final int ID_MESSAGE = 1;
    private static final int ID_SUMMARY = 2;
    static final int ID_SERVICE = 4;
    private static final int ID_BACKUP = 6;
    private static final int ID_TRANSFERS = 9;
    private static final String CHANNEL_TRANSFERS = "transfers";

    /**
     * A screen of zalor other than the app's own (the incoming call screen): while one is
     * resumed, a foreground service may start and a permission may be asked, but the app is
     * not "in front": no chat counts as seen and messages still notify.
     */
    interface Screen {}

    private static Notify instance;

    private final Map<String, Shown> lines = new ConcurrentHashMap<>();

    private final Context context;
    private final NotificationManager manager;
    /** The notifications and the service of calls. */
    final CallNotify calls;
    /** The widget and the launcher's shortcuts. */
    private final HomeSurfaces home;
    private Activity activity;
    private boolean resumed;
    /** The resumed screen, ZalorActivity or a {@link Screen}; see visibleScreen(). */
    private Activity visible;
    private boolean serviceWanted;
    /** Started with no activity, and Rust has not yet asked for the service itself. */
    private boolean held;
    private boolean serviceRunning;
    private boolean serviceForeground;
    private boolean permissionWanted;
    /** The wish comes from the user turning delivery on. */
    private boolean permissionAgain;

    // Set by configure(), in the app's language.
    private String readLabel = "";
    private String replyLabel = "";
    private String replyHint = "";
    private String muteLabel = "";
    private String likeLabel = "";
    private String publicText = "";
    private String you = "";
    String serviceText = "";
    private String failedText;

    private static native void nativeAttach(Notify notify);
    private static native void nativeForeground(boolean foreground);
    private static native void nativeOpen(String conv);
    static native boolean nativeReply(String conv, String text);
    static native boolean nativeMarkRead(String conv);
    static native void nativeDismissed(String conv);
    static native boolean nativeMute(String conv);
    static native boolean nativeLike(String conv, String msg);
    static native void nativeCancelTransfers();
    private static native void nativeNetworkAvailable(long network);
    private static native void nativeNetworkLost(long network);
    private static native void nativeWoke();

    private Notify(Context context) {
        this.context = context.getApplicationContext();
        manager = this.context.getSystemService(NotificationManager.class);
        // Until configure() gives them in the app's language.
        failedText = context.getString(R.string.notify_failed);
        calls = new CallNotify(this, this.context, manager);
        home = new HomeSurfaces(this, this.context);
        // Here, so once for the process whether an activity or a headless start comes first: a
        // second registration would report everything twice, and with none the app would never
        // count as in front.
        ((Application) this.context).registerActivityLifecycleCallbacks(this);
    }

    /** Null in a process where neither the activity nor {@link HeadlessStart} attached it. */
    static synchronized Notify get() {
        return instance;
    }

    /**
     * For a start by {@link HeadlessStart}, before the Rust side; {@code running}: there is one
     * already. The service that asks is in the foreground, and stays until Rust has said once
     * that it is wanted: until the account is back, it would say it is not.
     */
    static synchronized void attachWithoutActivity(Context context, boolean running) {
        boolean first = instance == null;
        if (first) {
            instance = new Notify(context);
        }
        if (!running) {
            instance.serviceWanted = true;
            instance.held = true;
        }
        if (first) {
            // Before nativeAttach, as in attach().
            ChatHeads.attach(instance.context);
            instance.calls.attach();
            instance.home.attach();
            nativeAttach(instance);
            instance.watchSystem();
        }
    }

    /** A headless start did not come to anything: nothing of it wants the service any more. */
    synchronized void startFailed() {
        if (held) {
            held = false;
            serviceWanted = false;
        }
    }

    static synchronized void attach(Activity activity, boolean freshStart) {
        boolean first = instance == null;
        if (first) {
            instance = new Notify(activity);
            // What a previous process left behind cannot be replied to any more.
            StoppedNotice.cancelOthers(instance.manager);
            instance.forgetPictures(null);
        }
        instance.activity = activity;
        ChatHeads.attach(activity);
        // Before nativeAttach, which may answer with calls into all three.
        instance.calls.attach();
        instance.home.attach();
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
            answer = intent.hasExtra(CallNotify.EXTRA_ANSWER);
            if (conv == null && !answer) {
                return;
            }
            ours = token(notify.preferences()).equals(intent.getStringExtra(EXTRA_TOKEN));
            callId = intent.getIntExtra(CallNotify.EXTRA_ANSWER, 0);
            intent.removeExtra(EXTRA_CONV);
            intent.removeExtra(CallNotify.EXTRA_ANSWER);
        } catch (RuntimeException e) {
            return;
        }
        if (ours && conv != null) {
            nativeOpen(conv);
        }
        if (ours && answer) {
            CallNotify.nativeAnswer(callId);
        }
    }

    /** Random, kept in the app's private preferences so that a tap still works after a restart. */
    static synchronized String token(SharedPreferences preferences) {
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

    /** labels (CallNotify takes its own from them): messages, quiet, calls, service channel; service text; read; reply; reply hint;
     *  lock-screen text; "you"; not sent; decline; answer; call in progress; the channels of
     *  groups, mentions, other notices, reactions and reminders; "mute 1 hour"; "like"; the
     *  four permission reasons. */
    public synchronized void configure(String[] labels) {
        serviceText = labels[4];
        readLabel = labels[5];
        replyLabel = labels[6];
        replyHint = labels[7];
        publicText = labels[8];
        you = labels[9];
        failedText = labels[10];
        muteLabel = labels[19];
        likeLabel = labels[20];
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
        NotificationChannel service = new NotificationChannel(
                CHANNEL_SERVICE, labels[3], NotificationManager.IMPORTANCE_LOW);
        service.setShowBadge(false);
        manager.createNotificationChannel(messages);
        if (Guard.locks(context)) {
            forgetConversations();
        }
        manager.createNotificationChannel(quiet);
        calls.configure(labels);
        manager.createNotificationChannel(service);
        syncService();
        calls.syncCallService();
    }

    /**
     * channel: an index of MESSAGE_CHANNELS. named: the chat is named and its text shown.
     * timeout: milliseconds until all of it has disappeared, or 0. like: the message "Like"
     * reacts to, or empty. car: offer it to Android Auto. pictures: per line, the name of its
     * photo's thumbnail (see picture), or empty. avatar: the chat's picture, and faces: per
     * line its sender's (both as Shortcuts.picture reads them), or empty. people: per line the
     * sender's id, or empty.
     */
    public void show(String conv, String title, boolean group, String[] senders, String[] texts,
            long[] times, boolean actions, boolean alert, boolean silent, int channel,
            String avatar, boolean named, long timeout, String like, boolean car,
            String[] pictures, String[] faces, String[] people, String account) {
        Bitmap picture = Shortcuts.picture(avatar);
        // A sender writes more than one line: drawn once.
        Map<String, Bitmap> drawn = new HashMap<>();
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
        Person last = null;
        for (int i = 0; i < texts.length; i++) {
            if (Build.VERSION.SDK_INT >= 28) {
                Person.Builder sender = new Person.Builder().setName(senders[i]);
                if (named) {
                    // The same person from one notification to the next.
                    String who = people[i].isEmpty() ? senders[i] : people[i];
                    sender.setKey(group ? conv + "/" + who : conv);
                }
                // A group's picture is the group's, not the sender's.
                Bitmap face = faces[i].isEmpty() ? (group ? null : picture)
                        : drawn.computeIfAbsent(faces[i], Shortcuts::picture);
                if (face != null) {
                    sender.setIcon(Icon.createWithAdaptiveBitmap(face));
                }
                last = sender.build();
                Notification.MessagingStyle.Message message =
                        new Notification.MessagingStyle.Message(texts[i], times[i], last);
                if (named && !pictures[i].isEmpty() && !Guard.locks(context)) {
                    attach(message, pictureFile(conv, pictures[i]));
                }
                style.addMessage(message);
            } else {
                style.addMessage(texts[i], times[i], senders[i]);
            }
        }
        Notification.Builder builder =
                base(silent ? CHANNEL_QUIET : MESSAGE_CHANNELS[channel])
                .setStyle(style)
                .setContentTitle(title)
                .setContentText(texts[texts.length - 1])
                .setCategory(category(channel))
                .setGroup(GROUP)
                .setAutoCancel(true)
                .setOnlyAlertOnce(!alert)
                .setContentIntent(openIntent(conv))
                .setDeleteIntent(broadcast(ACTION_DISMISS, conv, false));
        if (picture != null) {
            builder.setLargeIcon(Icon.createWithAdaptiveBitmap(picture));
        }
        // Do not disturb lets the people the user chose through by this.
        if (Build.VERSION.SDK_INT >= 28 && named && last != null) {
            builder.addPerson(last);
        }
        if (timeout > 0) {
            builder.setTimeoutAfter(timeout);
        }
        if (named) {
            lines.put(conv, new Shown(account, title, senders, texts));
        } else {
            lines.remove(conv);
        }
        // A chat with a shortcut is a "conversation" to the system, and may bubble. With an
        // app lock neither is offered: a bubble would show the chat without the passcode.
        if (named && Build.VERSION.SDK_INT >= 30 && !Guard.locks(context)) {
            Shortcuts.push(context, conv, title, picture);
            builder.setShortcutId(conv);
            builder.setLocusId(new LocusId(conv));
            // With chat heads on there are no bubbles: one chat is never both.
            if (!ChatHeads.replacesBubbles(context)) {
                builder.setBubbleMetadata(bubble(account, conv, title, picture));
            }
        }
        if (actions) {
            addActions(builder, conv, group, like, car && !Guard.locks(context));
        }
        manager.notify(conv, ID_MESSAGE, builder.build());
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

    /**
     * Reply and "mark as read", and a third: "like" in a one-to-one chat, "mute 1 hour" in a
     * group. A phone shows three; a watch is given all four. Each asks for the unlock. Only
     * where the car may have it do the buttons say what they are: Android Auto takes a
     * notification that has a reply and a "mark as read" which say so.
     */
    private void addActions(Notification.Builder builder, String conv, boolean group,
            String like, boolean car) {
        RemoteInput input = new RemoteInput.Builder(KEY_REPLY).setLabel(replyHint).build();
        // Mutable: the system writes the typed reply into it. The intent is explicit.
        Notification.Action reply = action(replyLabel, broadcast(ACTION_REPLY, conv, true),
                car ? Notification.Action.SEMANTIC_ACTION_REPLY : 0).addRemoteInput(input).build();
        Notification.Action read = action(readLabel, broadcast(ACTION_READ, conv, false),
                car ? Notification.Action.SEMANTIC_ACTION_MARK_AS_READ : 0).build();
        Notification.Action mute = action(muteLabel, broadcast(ACTION_MUTE, conv, false),
                car ? Notification.Action.SEMANTIC_ACTION_MUTE : 0).build();
        Notification.Action liked = null;
        if (!like.isEmpty()) {
            Intent intent = intent(ACTION_LIKE, conv).putExtra(EXTRA_MSG, like);
            liked = action(likeLabel, PendingIntent.getBroadcast(context, 0, intent,
                    PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE),
                    car ? Notification.Action.SEMANTIC_ACTION_THUMBS_UP : 0).build();
        }
        builder.addAction(reply).addAction(read)
                .addAction(liked != null && !group ? liked : mute);
        Notification.WearableExtender watch = new Notification.WearableExtender()
                .addAction(reply).addAction(read).addAction(mute);
        if (liked != null) {
            watch.addAction(liked);
        }
        builder.extend(watch);
    }

    /** A button that opens no screen; semantic: what it does, or 0 to not say. */
    private static Notification.Action.Builder action(String label, PendingIntent intent,
            int semantic) {
        Notification.Action.Builder action = new Notification.Action.Builder(null, label, intent);
        Bundle extras = new Bundle();
        extras.putBoolean(NO_UI, false);
        action.addExtras(extras);
        if (Build.VERSION.SDK_INT >= 28 && semantic != 0) {
            action.setSemanticAction(semantic);
        }
        if (Build.VERSION.SDK_INT >= 31) {
            action.setAuthenticationRequired(true);
        }
        return action;
    }

    /** By the index of MESSAGE_CHANNELS: what Do Not Disturb is told this is. */
    private static String category(int channel) {
        switch (MESSAGE_CHANNELS[channel]) {
            case "reminders":
                return Notification.CATEGORY_REMINDER;
            case "reactions":
                return Notification.CATEGORY_SOCIAL;
            default:
                return Notification.CATEGORY_MESSAGE;
        }
    }

    // ---- pictures of photos ----

    /** Where the thumbnails shown in notifications are: what the FileProvider may hand out,
     *  and what sign-out empties. */
    private File pictureFolder() {
        return new File(context.getCacheDir(), "shared/out/notify");
    }

    private File pictureFile(String conv, String key) {
        return new File(pictureFolder(), Integer.toHexString(conv.hashCode()) + "-" + key + ".jpg");
    }

    /** A thumbnail that arrived; the notification is shown again right after. */
    public void picture(String conv, String key, byte[] data) {
        File folder = pictureFolder();
        if (!folder.isDirectory() && !folder.mkdirs()) {
            return;
        }
        try (FileOutputStream out = new FileOutputStream(pictureFile(conv, key))) {
            out.write(data);
        } catch (IOException e) {
            // No room: the notification stays as words.
        }
    }

    /** Adds the thumbnail to its line, if it is here and is a picture. */
    private void attach(Notification.MessagingStyle.Message message, File file) {
        if (!file.isFile()) {
            return;
        }
        BitmapFactory.Options bounds = new BitmapFactory.Options();
        bounds.inJustDecodeBounds = true;
        BitmapFactory.decodeFile(file.getPath(), bounds);
        if (bounds.outMimeType == null) {
            return;
        }
        try {
            // The system lets the screens that draw notifications read it.
            message.setData(bounds.outMimeType, FileProvider.getUriForFile(
                    context, context.getPackageName() + ".files", file));
        } catch (IllegalArgumentException e) {
            // Outside what the provider hands out.
        }
    }

    /** Deletes the thumbnails of a chat, or with null every one. */
    private void forgetPictures(String conv) {
        File[] files = pictureFolder().listFiles();
        if (files == null) {
            return;
        }
        String prefix = conv == null ? "" : Integer.toHexString(conv.hashCode()) + "-";
        for (File file : files) {
            if (file.getName().startsWith(prefix)) {
                file.delete();
            }
        }
    }

    /**
     * "Sound and priority" of a chat: Android 11's page for the conversation, whose channel is
     * made only now; before that, and with an app lock (which keeps names out of the system's
     * settings), the page of the kind of chat.
     */
    public void conversationSettings(String conv, String name, String avatar, boolean group) {
        Activity a = activity();
        if (a == null) {
            return;
        }
        String parent = MESSAGE_CHANNELS[group ? 1 : 0];
        Intent settings = new Intent(Settings.ACTION_CHANNEL_NOTIFICATION_SETTINGS)
                .putExtra(Settings.EXTRA_APP_PACKAGE, context.getPackageName())
                .putExtra(Settings.EXTRA_CHANNEL_ID, parent);
        if (Build.VERSION.SDK_INT >= 30 && !Guard.locks(context)) {
            Shortcuts.push(context, conv, name, Shortcuts.picture(avatar));
            NotificationChannel own = manager.getNotificationChannel(parent, conv);
            if (own == null || own.getConversationId() == null) {
                NotificationChannel channel = new NotificationChannel(
                        parent + ":" + conv, name, NotificationManager.IMPORTANCE_HIGH);
                channel.setConversationId(parent, conv);
                channel.enableVibration(true);
                manager.createNotificationChannel(channel);
            }
            settings.putExtra(Settings.EXTRA_CONVERSATION_ID, conv);
        }
        a.runOnUiThread(() -> {
            try {
                a.startActivity(settings);
            } catch (ActivityNotFoundException e) {
                // No such page on this phone.
            }
        });
    }

    /** Deletes the channels of conversations: their names must not stay in the settings. */
    private void forgetConversation(String conv) {
        if (Build.VERSION.SDK_INT < 30) {
            return;
        }
        for (NotificationChannel channel : manager.getNotificationChannels()) {
            String id = channel.getConversationId();
            if (id != null && (conv == null || conv.equals(id))) {
                manager.deleteNotificationChannel(channel.getId());
            }
        }
    }

    /** Every conversation's: sign-out, another account, the app lock. */
    void forgetConversations() {
        HomeSurfaces.cleanUp(() -> forgetConversation(null), () -> forgetPictures(null));
    }

    /**
     * The files being sent or fetched, naming none; an empty title takes it down. percent: -1
     * while not known. longRunning: asks Android 16 to treat it as a Live Update.
     */
    public void transfers(String channelName, String title, String cancel, int percent,
            boolean longRunning) {
        if (title.isEmpty()) {
            manager.cancel(ID_TRANSFERS);
            return;
        }
        manager.createNotificationChannel(new NotificationChannel(
                CHANNEL_TRANSFERS, channelName, NotificationManager.IMPORTANCE_LOW));
        Intent intent = new Intent(context, NotificationActionReceiver.class)
                .setAction(ACTION_CANCEL_TRANSFERS);
        Notification.Builder builder = base(CHANNEL_TRANSFERS)
                .setContentTitle(title)
                .setContentText(null)
                .setCategory(Notification.CATEGORY_PROGRESS)
                .setOngoing(true)
                .setOnlyAlertOnce(true)
                // Should the process die, it does not stay for good.
                .setTimeoutAfter(10 * 60_000)
                .setContentIntent(openIntent(null));
        // Empty for what cannot be stopped: a backup.
        if (!cancel.isEmpty()) {
            builder.addAction(action(cancel, PendingIntent.getBroadcast(context, 0, intent,
                    PendingIntent.FLAG_IMMUTABLE), 0).build());
        }
        if (Build.VERSION.SDK_INT >= 36) {
            builder.setStyle(new Notification.ProgressStyle()
                    .addProgressSegment(new Notification.ProgressStyle.Segment(100))
                    .setProgress(Math.max(percent, 0))
                    .setProgressIndeterminate(percent < 0));
            if (longRunning) {
                Bundle extras = new Bundle();
                extras.putBoolean("android.requestPromotedOngoing", true);
                builder.addExtras(extras);
            }
        } else {
            builder.setProgress(100, Math.max(percent, 0), percent < 0);
        }
        manager.notify(ID_TRANSFERS, builder.build());
    }

    @TargetApi(30)
    private Notification.BubbleMetadata bubble(
            String account, String conv, String title, Bitmap picture) {
        // Chat ids repeat across accounts: the account is part of which bubble this is.
        Intent intent = new Intent(context, BubbleActivity.class)
                .setData(Uri.fromParts("zalor-conv", account + "/" + conv, null))
                .putExtra(EXTRA_ACCOUNT, account)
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

    /** Chat heads take over: the notifications that are up keep their words, not their bubble. */
    void dropBubbles() {
        if (Build.VERSION.SDK_INT < 30) {
            return;
        }
        BubbleActivity.closeAll();
        for (StatusBarNotification shown : manager.getActiveNotifications()) {
            Notification notification = shown.getNotification();
            if (notification.getBubbleMetadata() == null) {
                continue;
            }
            manager.notify(shown.getTag(), shown.getId(),
                    Notification.Builder.recoverBuilder(context, notification)
                            .setBubbleMetadata(null)
                            .setOnlyAlertOnce(true)
                            .build());
        }
    }

    /** What the notification of a chat shows now, for its bubble. */
    static final class Shown {
        final String account;
        final String title;
        final String[] senders;
        final String[] texts;

        Shown(String account, String title, String[] senders, String[] texts) {
            this.account = account;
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
    public void emptied(String conv) {
        HomeSurfaces.cleanUp(() -> BubbleActivity.close(conv), () -> cancel(conv),
                () -> forgetPictures(conv));
    }

    /** A chat that was hidden: nothing of it stays with the system. */
    public void gone(String conv) {
        HomeSurfaces.cleanUp(() -> ChatHeads.remove(conv), () -> emptied(conv),
                () -> forgetConversation(conv), () -> {
            // A missed call and whatever else names it.
            for (StatusBarNotification shown : manager.getActiveNotifications()) {
                if (ChatTags.about(shown.getTag(), conv)) {
                    manager.cancel(shown.getTag(), shown.getId());
                }
            }
        });
    }

    public void cancelAll() {
        lines.clear();
        HomeSurfaces.cleanUp(BubbleActivity::closeAll,
                () -> StoppedNotice.cancelOthers(manager), this::forgetConversations);
    }

    /**
     * A passcode was set: nothing that names a chat stays on screen, a bubble or chat head
     * included, or in the settings. Those notifications are the tagged ones (ChatTags).
     */
    void forgetChats() {
        lines.clear();
        HomeSurfaces.cleanUp(ChatHeads::removeAll, BubbleActivity::closeAll,
                this::forgetConversations, () -> {
            for (StatusBarNotification shown : manager.getActiveNotifications()) {
                if (shown.getTag() != null) {
                    manager.cancel(shown.getTag(), shown.getId());
                }
            }
        });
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

    /**
     * A button of {@code conv}'s notification was not carried out, said in its place. Needs no
     * running app.
     */
    static void notDone(Context context, String conv) {
        NotificationManager manager = context.getSystemService(NotificationManager.class);
        manager.notify(conv, ID_MESSAGE, new Notification.Builder(context, CHANNEL_QUIET)
                .setSmallIcon(R.drawable.ic_notify)
                .setContentTitle("zalor")
                .setContentText(context.getString(R.string.notify_failed))
                .setAutoCancel(true)
                .setContentIntent(PendingIntent.getActivity(context, 0,
                        openChat(context, conv), PendingIntent.FLAG_IMMUTABLE
                                | PendingIntent.FLAG_UPDATE_CURRENT))
                .build());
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
        if (wanted) {
            held = false;
        } else if (held) {
            return;
        }
        serviceWanted = wanted;
        syncService();
    }

    synchronized Activity activity() {
        return activity;
    }

    /**
     * The zalor screen the user sees now (ZalorActivity or a {@link Screen}), or null. Not null
     * means Android lets a foreground service start, and a permission can be asked from it. For
     * "the app is in front" use resumed().
     */
    synchronized Activity visibleScreen() {
        return visible;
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

    Notification.Builder base(String channel) {
        Notification generic = new Notification.Builder(context, channel)
                .setSmallIcon(R.drawable.ic_notify)
                .setContentTitle("zalor")
                .setContentText(publicText)
                .build();
        // The lock screen shows names and text only if the user lets it show private content.
        // Ringing shows on the lock screen whatever the settings say: it is answered there.
        boolean secret = !CallNotify.CHANNEL_CALLS.equals(channel) && !Guard.onLockScreen(context);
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

    private Intent intent(String action, String conv) {
        return new Intent(context, NotificationActionReceiver.class)
                .setAction(action)
                .setData(Uri.fromParts("zalor-conv", conv, null))
                .putExtra(EXTRA_CONV, conv);
    }

    private PendingIntent broadcast(String action, String conv, boolean mutable) {
        Intent intent = intent(action, conv);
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
        if (serviceWanted && !serviceRunning && visible != null && !serviceText.isEmpty()) {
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

    SharedPreferences preferences() {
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
        // Only the app's screens are "the app in front". A bubble over another app is not: it
        // must not mark chats read, answer a call or take a permission question.
        boolean app = a instanceof ZalorActivity;
        if (!app && !(a instanceof Screen)) {
            return;
        }
        synchronized (this) {
            visible = a;
            if (app) {
                activity = a;
                resumed = true;
            }
        }
        ChatHeads.inFront(true, app);
        if (app) {
            nativeForeground(true);
        }
        syncService();
        calls.syncCallService();
        if (app) {
            syncPermission();
        }
    }

    @Override
    public void onActivityPaused(Activity a) {
        boolean left;
        synchronized (this) {
            left = visible == a;
            if (left) {
                visible = null;
            }
        }
        if (left) {
            ChatHeads.inFront(false, false);
        }
        if (!(a instanceof ZalorActivity)) {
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
