package io.github.tnowad.zalor;

import android.Manifest;
import android.app.Activity;
import android.app.AlertDialog;
import android.app.KeyguardManager;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Person;
import android.content.ActivityNotFoundException;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.content.pm.ServiceInfo;
import android.graphics.Bitmap;
import android.graphics.drawable.Icon;
import android.media.AudioAttributes;
import android.media.RingtoneManager;
import android.net.Uri;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.provider.Settings;
import android.util.Log;

/**
 * The notifications of calls, the service of a running call and what the call screen
 * ({@link IncomingCallActivity}) shows; {@link Notify} holds the one instance. Rust
 * (src/notify/calls.rs) calls in from its own threads and decides what may be named. The state
 * here is guarded by the {@code Notify} monitor, which also guards whether the app is in front.
 */
public final class CallNotify implements CallTelecom.Calls {
    static final String ACTION_DECLINE = "decline";
    static final String EXTRA_CALL = "io.github.tnowad.zalor.call";
    static final String EXTRA_ANSWER = "io.github.tnowad.zalor.answer";
    private static final String EXTRA_CALL_BACK = "io.github.tnowad.zalor.call_back";
    private static final String EXTRA_VIDEO = "io.github.tnowad.zalor.video";
    private static final String EXTRA_MISSED = "io.github.tnowad.zalor.missed";
    private static final String ACTION_MISSED_CHAT = "io.github.tnowad.zalor.MISSED_CHAT";
    static final String CHANNEL_CALLS = "calls";
    /** Calls while zalor's sounds are off: still loud enough to take the screen. */
    private static final String CHANNEL_CALLS_QUIET = "calls_quiet";
    private static final int ID_CALL = 3;
    static final int ID_CALL_SERVICE = 5;
    static final long RING_MS = 60_000;

    /** The words, in the order notify/calls.rs gives them. */
    static final int ANSWER = 0;
    static final int ANSWER_NO_CAMERA = 1;
    static final int DECLINE = 2;
    static final int MESSAGE = 3;
    static final int HANG_UP = 4;
    static final int MUTE = 5;
    static final int UNMUTE = 6;
    static final int SPEAKER_ON = 7;
    static final int SPEAKER_OFF = 8;
    static final int OPEN_CALL = 9;
    private static final int CALL_BACK = 10;
    private static final int FULL_SCREEN_ASK = 11;
    private static final int ALLOW = 12;
    private static final int NOT_NOW = 13;
    private static final int QUIET_CHANNEL = 14;
    static final int AUDIO_OUTPUT = 15;
    /** Followed by the other three, in CallRoute's order. */
    static final int ROUTE_EARPIECE = 16;

    /** A call that rings here. */
    static final class Ringing {
        int id;
        String name;
        String text;
        /** The chat, if it may be opened from the call; else empty. */
        String conv;
        /** A picture file, or empty. */
        String avatar;
        boolean video;
        boolean silent;
    }

    /** A call that was placed or answered. */
    static final class Ongoing {
        String name;
        String status;
        String avatar;
        /** Milliseconds since the epoch, or 0 before the call connected. */
        long connectedAt;
        boolean muted;
        boolean speaker;
        boolean video;
        boolean held;
    }

    private final Notify notify;
    private final Context context;
    private final NotificationManager manager;
    private final Handler main = new Handler(Looper.getMainLooper());
    private boolean callWanted;
    private boolean callRunning;
    private boolean callForeground;
    /** The service types the running call service was started for. */
    private int callTypes;
    private Ringing ringing;
    private Ongoing ongoing;
    private String[] words;
    private IncomingCallActivity screen;
    /** The ringing call whose sound the user stopped. */
    private int silenced;

    // Set by configure(), in the app's language.
    private String inCallText;

    private static native void nativeAttach(CallNotify calls);
    static native void nativeAnswer(int callId);
    /** Answers at once, whether or not the app is in front or unlocked. */
    static native void nativeAccept(int callId, boolean camera);
    static native void nativeDecline(int callId);
    private static native void nativeCallBack(String conv, boolean video);
    /** The system holds or resumes the call (a phone call came and went). */
    private static native void nativeHold(boolean on);
    private static native void nativeSystemMuted(boolean on);
    /** The system took the call or moved its sound. */
    private static native void nativeSystemChanged();
    static native boolean nativeAppLocked();
    private static native boolean nativeNamed(
            boolean screen, boolean locked, boolean passcode, boolean onLockScreen);

    CallNotify(Notify notify, Context context, NotificationManager manager) {
        this.notify = notify;
        this.context = context;
        this.manager = manager;
        // Until configure() gives it in the app's language.
        inCallText = context.getString(R.string.notify_in_call);
    }

    /** Gives Rust the object it calls. */
    void attach() {
        nativeAttach(this);
    }

    /** labels: Notify.configure's. */
    void configure(String[] labels) {
        inCallText = labels[13];
        NotificationChannel calls = new NotificationChannel(
                CHANNEL_CALLS, labels[2], NotificationManager.IMPORTANCE_HIGH);
        Uri ring = RingtoneManager.getDefaultUri(RingtoneManager.TYPE_RINGTONE);
        calls.setSound(ring, new AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_NOTIFICATION_RINGTONE)
                .build());
        calls.enableVibration(true);
        manager.createNotificationChannel(calls);
    }

    /** A button of a call notification or of picture in picture. False if it is not one. */
    static boolean received(Notify notify, Intent intent) {
        String action = intent.getAction();
        if (Pip.ACTION.equals(action)) {
            Pip.nativeCallButton(intent.getIntExtra(Pip.EXTRA_BUTTON, -1));
            return true;
        }
        if (ACTION_DECLINE.equals(action)) {
            nativeDecline(intent.getIntExtra(EXTRA_CALL, 0));
            notify.calls.callOver();
            return true;
        }
        return false;
    }

    /**
     * "Call back" or "Message" of a missed call, which open {@link ZalorActivity}. It is
     * exported, so only an intent carrying our own token counts; reopening from the recent apps
     * repeats an old one and does nothing.
     */
    static void opened(Intent intent) {
        Notify notify = Notify.get();
        if (notify == null || intent == null
                || (intent.getFlags() & Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY) != 0) {
            return;
        }
        String conv;
        String missed;
        boolean video;
        // Another app's extras may hold what cannot be unpacked, which throws.
        try {
            conv = intent.getStringExtra(EXTRA_CALL_BACK);
            missed = intent.getStringExtra(EXTRA_MISSED);
            if (conv == null && missed == null) {
                return;
            }
            if (!Notify.token(notify.preferences())
                    .equals(intent.getStringExtra(Notify.EXTRA_TOKEN))) {
                return;
            }
            video = intent.getBooleanExtra(EXTRA_VIDEO, false);
            intent.removeExtra(EXTRA_CALL_BACK);
            intent.removeExtra(EXTRA_MISSED);
        } catch (RuntimeException e) {
            return;
        }
        if (missed != null) {
            notify.calls.manager.cancel(missed, ID_CALL);
        }
        if (conv != null) {
            nativeCallBack(conv, video);
        }
    }

    // ---- called from Rust -----------------------------------------------------------------------

    /** The words of the call surfaces in the app's language, given before each use. */
    public void words(String[] said) {
        synchronized (notify) {
            words = said;
        }
        NotificationChannel quiet = new NotificationChannel(
                CHANNEL_CALLS_QUIET, said[QUIET_CHANNEL], NotificationManager.IMPORTANCE_HIGH);
        quiet.setSound(null, null);
        manager.createNotificationChannel(quiet);
    }

    public void call(int id, String name, String text, boolean silent, boolean video, String conv,
            String avatar) {
        Ringing call = new Ringing();
        call.id = id;
        call.name = name;
        call.text = text;
        call.silent = silent;
        call.video = video;
        call.conv = conv;
        call.avatar = avatar;
        synchronized (notify) {
            ringing = call;
        }
        CallTelecom.ringing(context, this, id, named(false) ? name : "Zalo", video);
        postRinging(call);
        refreshScreen();
    }

    /** The call stopped ringing. */
    public void callOver() {
        synchronized (notify) {
            ringing = null;
            // A call that was taken is running already.
            if (ongoing == null) {
                CallTelecom.rungOut();
            }
        }
        manager.cancel(ID_CALL);
        refreshScreen();
    }

    /** A call nobody took. conv is empty when the chat may not be opened from here. */
    public void missed(String title, String text, String conv, boolean callBack, boolean video) {
        String tag = conv.isEmpty() ? "missed" : ChatTags.of("missed", conv);
        Notification.Builder builder = notify.base(Notify.CHANNEL_QUIET)
                .setContentTitle(title)
                .setContentText(text)
                .setCategory(Notification.CATEGORY_MISSED_CALL)
                .setAutoCancel(true);
        if (conv.isEmpty()) {
            builder.setContentIntent(notify.openIntent(null));
        } else {
            PendingIntent message = missedChat(conv, tag);
            builder.setContentIntent(message);
            if (callBack) {
                Intent back = new Intent(context, ZalorActivity.class)
                        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_SINGLE_TOP)
                        .setData(Uri.fromParts("zalor-callback", conv, null))
                        .putExtra(EXTRA_CALL_BACK, conv)
                        .putExtra(EXTRA_VIDEO, video)
                        .putExtra(EXTRA_MISSED, tag)
                        .putExtra(Notify.EXTRA_TOKEN, Notify.token(notify.preferences()));
                builder.addAction(action(CALL_BACK, PendingIntent.getActivity(context, 0, back,
                        PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT)));
            }
            builder.addAction(action(MESSAGE, message));
        }
        manager.notify(tag, ID_CALL, builder.build());
    }

    /** The running call as it is now, for its notification and the call screen. */
    public void ongoing(String name, String status, String avatar, long connectedAt, boolean muted,
            boolean speaker, boolean video, boolean outgoing, boolean held) {
        Ongoing call = new Ongoing();
        call.name = name;
        call.status = status;
        call.avatar = avatar;
        call.connectedAt = connectedAt;
        call.muted = muted;
        call.speaker = speaker;
        call.video = video;
        call.held = held;
        CallTelecom.running(context, this, named(false) ? name : "Zalo", video,
                connectedAt > 0, held);
        boolean placed;
        synchronized (notify) {
            placed = ongoing == null && outgoing;
            ongoing = call;
            postOngoing();
        }
        if (placed) {
            askFullScreen();
        }
        refreshScreen();
    }

    /** No call runs. */
    public void ended() {
        synchronized (notify) {
            ongoing = null;
            CallTelecom.ended();
            if (!callRunning) {
                manager.cancel(ID_CALL_SERVICE);
            }
        }
        refreshScreen();
    }

    /** For the picture-in-picture window and its buttons. */
    public void callState(boolean running, boolean muted, boolean video, boolean cameraOn,
            boolean mayFloat) {
        Pip.set(running && mayFloat, muted, video, cameraOn);
    }

    public void callService(boolean wanted) {
        synchronized (notify) {
            callWanted = wanted;
            syncCallService();
        }
    }

    /** Whether an incoming call may take the whole screen (the user can turn it off). */
    public boolean fullScreenAllowed() {
        return Build.VERSION.SDK_INT < 34 || manager.canUseFullScreenIntent();
    }

    public void openFullScreenSettings() {
        if (Build.VERSION.SDK_INT < 34) {
            return;
        }
        Intent page = new Intent(Settings.ACTION_MANAGE_APP_USE_FULL_SCREEN_INTENT,
                Uri.fromParts("package", context.getPackageName(), null))
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        try {
            context.startActivity(page);
        } catch (ActivityNotFoundException e) {
            // No such page on this phone.
        }
    }

    public boolean systemCallsSupported() {
        return CallTelecom.supported(context);
    }

    public boolean systemCalls() {
        return CallTelecom.enabled(context);
    }

    public void setSystemCalls(boolean on) {
        CallTelecom.setEnabled(context, on);
    }

    // ---- asked by the system's call handling (CallTelecom), main thread -------------------------

    @Override
    public void telecomAnswer(int call) {
        // A headset shows nothing: the camera stays off.
        nativeAccept(call, false);
    }

    @Override
    public void telecomHangUp(boolean ringingCall, int call) {
        if (ringingCall) {
            nativeDecline(call);
            callOver();
        } else {
            Pip.nativeCallButton(Pip.HANG_UP);
        }
    }

    @Override
    public void telecomHold(boolean on) {
        nativeHold(on);
    }

    @Override
    public void telecomMute(boolean on) {
        nativeSystemMuted(on);
    }

    @Override
    public void telecomSilence() {
        silence();
    }

    @Override
    public void telecomChanged() {
        syncCallService();
        nativeSystemChanged();
        refreshScreen();
    }

    // ---- for the call screen and the service ----------------------------------------------------

    /**
     * Whether a call may be named on this phone now, on the call screen ({@code onScreen}) or
     * in the ringing notification (zalor_ui::call_surface).
     */
    boolean named(boolean onScreen) {
        boolean locked = context.getSystemService(KeyguardManager.class).isKeyguardLocked();
        return nativeNamed(onScreen, locked, Guard.locks(context), Guard.onLockScreen(context));
    }

    /** Stops the ringtone and vibration; the call goes on ringing on screen. */
    void silence() {
        Ringing call = ringing();
        if (call == null || call.silent || silenced == call.id) {
            return;
        }
        silenced = call.id;
        // A new quiet one in its place: what was insistent stops with the old.
        manager.cancel(ID_CALL);
        postRinging(call);
    }

    Ringing ringing() {
        synchronized (notify) {
            return ringing;
        }
    }

    Ongoing ongoingCall() {
        synchronized (notify) {
            return ongoing;
        }
    }

    String word(int which) {
        synchronized (notify) {
            return words == null ? "" : words[which];
        }
    }

    void screen(IncomingCallActivity shown) {
        synchronized (notify) {
            screen = shown;
        }
    }

    void screenGone(IncomingCallActivity gone) {
        synchronized (notify) {
            if (screen == gone) {
                screen = null;
            }
        }
    }

    private void refreshScreen() {
        main.post(() -> {
            IncomingCallActivity shown;
            synchronized (notify) {
                shown = screen;
            }
            if (shown != null) {
                shown.refresh();
            }
        });
    }

    /** What the call service shows; {@code styled}: with the system's call style. */
    Notification serviceNotification(boolean styled) {
        synchronized (notify) {
            if (ongoing != null) {
                return ongoingNotification(ongoing, styled && Build.VERSION.SDK_INT >= 31);
            }
        }
        return notify.base(Notify.CHANNEL_SERVICE)
                .setContentTitle("zalor")
                .setContentText(inCallText)
                .setCategory(Notification.CATEGORY_SERVICE)
                .setOngoing(true)
                .setContentIntent(notify.openIntent(null))
                .build();
    }

    // ---- notifications --------------------------------------------------------------------------

    private void postRinging(Ringing call) {
        try {
            manager.notify(ID_CALL, ringingNotification(call, Build.VERSION.SDK_INT >= 31));
        } catch (RuntimeException e) {
            // A phone that will not take the call style here still has to ring.
            manager.notify(ID_CALL, ringingNotification(call, false));
        }
    }

    private Notification.Action action(int word, PendingIntent intent) {
        return new Notification.Action.Builder((Icon) null, word(word), intent).build();
    }

    private PendingIntent missedChat(String conv, String tag) {
        Intent chat = Notify.openChat(context, conv)
                .setAction(ACTION_MISSED_CHAT)
                .putExtra(EXTRA_MISSED, tag);
        return PendingIntent.getActivity(context, 0, chat,
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
    }

    /** The call screen, which with {@code answer} takes the call at once. */
    private PendingIntent callScreen(int id, boolean answer, boolean camera) {
        String what = !answer ? "screen" : camera ? "answer" : "voice";
        Intent intent = new Intent(context, IncomingCallActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_NO_USER_ACTION)
                // The data makes one PendingIntent for each of the three.
                .setData(Uri.fromParts("zalor-call", id + ":" + what, null))
                .putExtra(EXTRA_CALL, id)
                .putExtra(IncomingCallActivity.EXTRA_ANSWER_NOW, answer)
                .putExtra(EXTRA_VIDEO, camera);
        return PendingIntent.getActivity(context, 0, intent,
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
    }

    static boolean cameraOf(Intent intent) {
        return intent.getBooleanExtra(EXTRA_VIDEO, false);
    }

    /** Only for CallStyle, so never under Android 12. */
    @android.annotation.TargetApi(31)
    private Person person(String name, String avatar) {
        Person.Builder person = new Person.Builder().setName(name).setImportant(true);
        Bitmap picture = Shortcuts.picture(avatar);
        if (picture != null) {
            person.setIcon(Icon.createWithAdaptiveBitmap(picture));
        }
        return person.build();
    }

    private Notification ringingNotification(Ringing call, boolean styled) {
        PendingIntent screenIntent = callScreen(call.id, false, call.video);
        boolean silent = call.silent || silenced == call.id;
        boolean named = named(false);
        String name = named ? call.name : "Zalo";
        String avatar = named ? call.avatar : "";
        Notification.Builder builder =
                notify.base(silent ? CHANNEL_CALLS_QUIET : CHANNEL_CALLS)
                        .setVisibility(Notification.VISIBILITY_PRIVATE)
                        .setContentTitle(name)
                        .setContentText(call.text)
                        .setCategory(Notification.CATEGORY_CALL)
                        .setOngoing(true)
                        .setTimeoutAfter(RING_MS)
                        .setContentIntent(screenIntent)
                        // Without the permission the system shows the heads-up notification.
                        .setFullScreenIntent(screenIntent, true);
        Intent decline = new Intent(context, NotificationActionReceiver.class)
                .setAction(ACTION_DECLINE)
                .putExtra(EXTRA_CALL, call.id);
        PendingIntent declined = PendingIntent.getBroadcast(context, call.id, decline,
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        PendingIntent answered = callScreen(call.id, true, call.video);
        if (styled && Build.VERSION.SDK_INT >= 31) {
            builder.setStyle(Notification.CallStyle
                    .forIncomingCall(person(name, avatar), declined, answered)
                    .setIsVideo(call.video));
        } else {
            builder.addAction(action(DECLINE, declined));
            builder.addAction(action(ANSWER, answered));
        }
        if (call.video) {
            builder.addAction(action(ANSWER_NO_CAMERA, callScreen(call.id, true, false)));
        }
        Notification notification = builder.build();
        if (!silent) {
            // Rings until cancelled or timed out.
            notification.flags |= Notification.FLAG_INSISTENT;
        }
        return notification;
    }

    private PendingIntent button(int button) {
        Intent intent = new Intent(context, NotificationActionReceiver.class)
                .setAction(Pip.ACTION)
                .putExtra(Pip.EXTRA_BUTTON, button);
        return PendingIntent.getBroadcast(context, button, intent,
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
    }

    private Notification ongoingNotification(Ongoing call, boolean styled) {
        Notification.Builder builder = notify.base(Notify.CHANNEL_SERVICE)
                .setContentTitle(call.name)
                .setContentText(call.status)
                .setCategory(Notification.CATEGORY_CALL)
                .setOngoing(true)
                .setOnlyAlertOnce(true)
                .setContentIntent(notify.openIntent(null));
        if (call.connectedAt > 0) {
            builder.setWhen(call.connectedAt).setShowWhen(true).setUsesChronometer(true);
        }
        PendingIntent hangUp = button(Pip.HANG_UP);
        if (styled && Build.VERSION.SDK_INT >= 31) {
            builder.setStyle(Notification.CallStyle
                    .forOngoingCall(person(call.name, call.avatar), hangUp)
                    .setIsVideo(call.video));
            if (Build.VERSION.SDK_INT >= 36) {
                // Android 16's Live Update, if the user leaves it on.
                builder.getExtras().putBoolean("android.requestPromotedOngoing", true);
            }
        } else {
            builder.addAction(action(HANG_UP, hangUp));
        }
        builder.addAction(action(call.muted ? UNMUTE : MUTE, button(Pip.MUTE)));
        builder.addAction(action(call.speaker ? SPEAKER_OFF : SPEAKER_ON, button(Pip.SPEAKER)));
        return builder.build();
    }

    /** Holding the Notify monitor. */
    private void postOngoing() {
        if (ongoing == null) {
            return;
        }
        if (callForeground) {
            try {
                manager.notify(ID_CALL_SERVICE, serviceNotification(true));
            } catch (RuntimeException e) {
                manager.notify(ID_CALL_SERVICE, serviceNotification(false));
            }
        } else if (!callRunning) {
            // No service (no microphone or camera permission): the call style is not allowed.
            manager.notify(ID_CALL_SERVICE, serviceNotification(false));
        }
    }

    /** Once, at the first call placed: offer the system's page if the screen is refused. */
    private void askFullScreen() {
        if (fullScreenAllowed()) {
            return;
        }
        main.post(() -> {
            Activity activity = notify.activity();
            SharedPreferences preferences = notify.preferences();
            if (!(activity instanceof ZalorActivity) || activity.isFinishing()
                    || preferences.getBoolean("fsi_asked", false) || nativeAppLocked()) {
                return;
            }
            preferences.edit().putBoolean("fsi_asked", true).apply();
            new AlertDialog.Builder(activity)
                    .setMessage(word(FULL_SCREEN_ASK))
                    .setPositiveButton(word(ALLOW), (dialog, which) -> openFullScreenSettings())
                    .setNegativeButton(word(NOT_NOW), null)
                    .show();
        });
    }

    // ---- the service ----------------------------------------------------------------------------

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
        // A call the system knows may hold its service as a phone call.
        if (Build.VERSION.SDK_INT >= 29 && CallTelecom.routing()) {
            types |= ServiceInfo.FOREGROUND_SERVICE_TYPE_PHONE_CALL;
        }
        return types;
    }

    /**
     * A zalor screen is visible, so Android lets the call's service start with the microphone
     * and camera types. The one place that asks: the call screen counts as much as the app.
     */
    private boolean screenVisible() {
        // The screen is asked too: the fallback of a call screen with no window of the app left.
        return notify.visibleScreen() != null || screen != null && screen.visible();
    }

    void syncCallService() {
        synchronized (notify) {
            Intent intent = new Intent(context, CallService.class);
            int types = callWanted ? callServiceTypes(context) : 0;
            // Android 14 gives these types to an app in the foreground, or to a call the system
            // knows. A permission granted mid-call restarts it with the new type, when its
            // dialog closes.
            boolean start = types != 0 && !notify.serviceText.isEmpty()
                    && (screenVisible() && (!callRunning || types != callTypes)
                            || CallTelecom.routing() && !callRunning);
            if (start) {
                try {
                    context.startForegroundService(intent);
                    callRunning = true;
                    callTypes = types;
                } catch (IllegalStateException | SecurityException e) {
                    // Not from the background here: when a screen shows.
                    Log.w("zalor", "the call's service may not start now: " + e);
                }
            } else if (!callWanted && callRunning && callForeground) {
                context.stopService(intent);
                callRunning = false;
                callForeground = false;
            }
        }
    }

    /** types: what the service got, less than asked where the app is in the background. */
    void callServiceStarted(int types) {
        synchronized (notify) {
            callTypes = types;
            callRunning = true;
            callForeground = true;
            // What changed while it was starting.
            postOngoing();
            syncCallService();
        }
    }

    void callServiceStopped() {
        synchronized (notify) {
            callRunning = false;
            callForeground = false;
            // A call without the service (its permissions taken back) keeps a plain one.
            postOngoing();
        }
    }
}
