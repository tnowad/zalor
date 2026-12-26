package io.github.tnowad.zalor;

import android.Manifest;
import android.app.Activity;
import android.app.KeyguardManager;
import android.app.NotificationManager;
import android.content.Intent;
import android.graphics.Bitmap;
import android.graphics.Color;
import android.graphics.Outline;
import android.graphics.drawable.GradientDrawable;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.view.Gravity;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewOutlineProvider;
import android.view.WindowManager;
import android.widget.Button;
import android.widget.Chronometer;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.PopupMenu;
import android.widget.ScrollView;
import android.widget.TextView;

/**
 * The call screen of plain views, over the lock screen: a ringing call to answer, decline or
 * write to, and once answered the call's mute, loudspeaker and hang up. It draws no chat, so it
 * needs neither the device unlocked nor the app lock opened; with a passcode, or on a locked
 * phone with "Show on the lock screen" off, it names nobody. Its words and state come from
 * {@link CallNotify}.
 */
public final class IncomingCallActivity extends Activity implements Notify.Screen {
    static final String EXTRA_ANSWER_NOW = "answer_now";
    private static final int TEXT = 0xFFFFFFFF;
    private static final int BACKGROUND = 0xFF15181E;
    private static final int PLAIN = 0xFF3A404B;
    private static final int GREEN = 0xFF1E8E3E;
    private static final int RED = 0xFFD93025;

    private final Handler main = new Handler(Looper.getMainLooper());
    private final Runnable rungOut = this::rungOut;
    private CallNotify calls;
    private KeyguardManager keyguard;
    private boolean answering;
    private boolean resumed;
    private boolean gone;

    @Override
    protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        Notify notify = Notify.get();
        if (notify == null) {
            // A new process: the call went with the one that held the connection.
            StoppedNotice.cancelOthers(getSystemService(NotificationManager.class));
            finishAndRemoveTask();
            return;
        }
        calls = notify.calls;
        keyguard = getSystemService(KeyguardManager.class);
        if (Build.VERSION.SDK_INT >= 27) {
            setShowWhenLocked(true);
            setTurnScreenOn(true);
        } else {
            getWindow().addFlags(WindowManager.LayoutParams.FLAG_SHOW_WHEN_LOCKED
                    | WindowManager.LayoutParams.FLAG_TURN_SCREEN_ON);
        }
        calls.screen(this);
        refresh();
        if (saved == null) {
            take(getIntent());
        }
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        if (calls != null) {
            refresh();
            take(intent);
        }
    }

    /** Visible: the call's service may start (CallNotify.screenVisible). */
    @Override
    protected void onResume() {
        super.onResume();
        resumed = true;
        if (calls != null) {
            calls.syncCallService();
        }
    }

    @Override
    protected void onPause() {
        resumed = false;
        super.onPause();
    }

    /** On screen. Main thread. */
    boolean visible() {
        return resumed;
    }

    /** A volume key while it rings stops the sound, as on the phone's own call screen. */
    @Override
    public boolean onKeyDown(int key, KeyEvent event) {
        if (calls != null && calls.ringing() != null
                && (key == KeyEvent.KEYCODE_VOLUME_DOWN || key == KeyEvent.KEYCODE_VOLUME_UP
                        || key == KeyEvent.KEYCODE_VOLUME_MUTE)) {
            calls.silence();
            return true;
        }
        return super.onKeyDown(key, event);
    }

    @Override
    protected void onDestroy() {
        // A question still up goes with the screen, and answers no call.
        gone = true;
        Permissions.detach(this);
        main.removeCallbacks(rungOut);
        if (calls != null) {
            calls.screenGone(this);
        }
        super.onDestroy();
    }

    /** The Answer button of the notification opens the screen to take the call at once. */
    private void take(Intent intent) {
        CallNotify.Ringing call = calls.ringing();
        if (call != null && intent.getBooleanExtra(EXTRA_ANSWER_NOW, false)
                && intent.getIntExtra(CallNotify.EXTRA_CALL, 0) == call.id) {
            answer(call, CallNotify.cameraOf(intent));
        }
    }

    /** Draws the call as it is now; closes when there is none. */
    void refresh() {
        if (isFinishing() || isDestroyed()) {
            return;
        }
        main.removeCallbacks(rungOut);
        CallNotify.Ringing ringing = calls.ringing();
        CallNotify.Ongoing ongoing = calls.ongoingCall();
        if (ringing != null) {
            incoming(ringing);
            main.postDelayed(rungOut, CallNotify.RING_MS + 2000);
        } else if (ongoing != null) {
            running(ongoing);
        } else {
            finishAndRemoveTask();
        }
    }

    /** No word came that the call is over. */
    private void rungOut() {
        finishAndRemoveTask();
    }

    private void incoming(CallNotify.Ringing call) {
        LinearLayout column = column(call.name, call.avatar);
        column.addView(line(call.text, 16));
        space(column);
        LinearLayout row = row(column);
        button(row, calls.word(CallNotify.DECLINE), RED, v -> {
            CallNotify.nativeDecline(call.id);
            calls.callOver();
        });
        button(row, calls.word(CallNotify.ANSWER), GREEN, v -> answer(call, call.video));
        if (call.video) {
            button(row(column), calls.word(CallNotify.ANSWER_NO_CAMERA), GREEN,
                    v -> answer(call, false));
        }
        if (!call.conv.isEmpty()) {
            button(row(column), calls.word(CallNotify.MESSAGE), PLAIN, v -> message(call));
        }
    }

    private void running(CallNotify.Ongoing call) {
        LinearLayout column = column(call.name, call.avatar);
        if (call.connectedAt > 0) {
            Chronometer timer = new Chronometer(this);
            timer.setBase(SystemClock.elapsedRealtime()
                    - Math.max(0, System.currentTimeMillis() - call.connectedAt));
            style(timer, 16);
            timer.start();
            column.addView(timer);
        } else {
            column.addView(line(call.status, 16));
        }
        space(column);
        LinearLayout row = row(column);
        button(row, calls.word(call.muted ? CallNotify.UNMUTE : CallNotify.MUTE), PLAIN,
                v -> Pip.nativeCallButton(Pip.MUTE));
        MediaBridge media = MediaBridge.made();
        int routes = media == null ? 0 : media.audioRoutes();
        if (Integer.bitCount(routes & 0xff) > 2) {
            // More than a phone's two: a menu.
            button(row, calls.word(CallNotify.AUDIO_OUTPUT), PLAIN,
                    v -> routeMenu(v, media, routes));
        } else {
            button(row, calls.word(call.speaker ? CallNotify.SPEAKER_OFF : CallNotify.SPEAKER_ON),
                    PLAIN, v -> Pip.nativeCallButton(Pip.SPEAKER));
        }
        button(row(column), calls.word(CallNotify.HANG_UP), RED,
                v -> Pip.nativeCallButton(Pip.HANG_UP));
        button(row(column), calls.word(CallNotify.OPEN_CALL), PLAIN,
                v -> unlocked(this::openCall));
    }

    private void routeMenu(View anchor, MediaBridge media, int routes) {
        PopupMenu menu = new PopupMenu(this, anchor);
        int current = (routes >> 8) - 1;
        for (int route = 0; route < CallRoute.COUNT; route++) {
            if (CallRoute.has(routes, route)) {
                menu.getMenu().add(1, route, route, calls.word(CallNotify.ROUTE_EARPIECE + route))
                        .setCheckable(true)
                        .setChecked(route == current);
            }
        }
        menu.getMenu().setGroupCheckable(1, true, true);
        menu.setOnMenuItemClickListener(item -> {
            media.pickAudioRoute(item.getItemId());
            refresh();
            return true;
        });
        menu.show();
    }

    /**
     * Asks for the microphone, and the camera if it is to be on, then answers either way.
     * Android's question does not show over the lock screen, so where one is due the phone is
     * unlocked first.
     */
    private void answer(CallNotify.Ringing call, boolean camera) {
        boolean video = camera && call.video;
        if (due(Manifest.permission.RECORD_AUDIO) || video && due(Manifest.permission.CAMERA)) {
            unlocked(() -> ask(call.id, video));
        } else {
            ask(call.id, video);
        }
    }

    private boolean due(String permission) {
        return !Permissions.granted(this, permission) && !Permissions.blocked(this, permission);
    }

    private void ask(int id, boolean video) {
        if (answering) {
            return;
        }
        answering = true;
        Permissions.request(this, Manifest.permission.RECORD_AUDIO, microphone -> {
            if (!microphone) {
                // The call's audio would ask again as it starts.
                Permissions.refusedJustNow(Manifest.permission.RECORD_AUDIO);
            }
            if (video) {
                Permissions.request(this, Manifest.permission.CAMERA,
                        allowed -> accept(id, allowed));
            } else {
                accept(id, false);
            }
        });
    }

    private void accept(int id, boolean camera) {
        answering = false;
        if (gone) {
            return;
        }
        CallNotify.nativeAccept(id, camera);
        // Behind the lock screen or the app lock the call stays here: no chat is opened.
        if (!keyguard.isKeyguardLocked() && !CallNotify.nativeAppLocked()) {
            openCall();
        }
    }

    private void openCall() {
        startActivity(new Intent(this, ZalorActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_SINGLE_TOP));
        finishAndRemoveTask();
    }

    private void message(CallNotify.Ringing call) {
        unlocked(() -> {
            CallNotify.nativeDecline(call.id);
            startActivity(Notify.openChat(this, call.conv));
            calls.callOver();
        });
    }

    /** Runs {@code then} once the phone's lock screen is out of the way. */
    private void unlocked(Runnable then) {
        if (!keyguard.isKeyguardLocked()) {
            then.run();
            return;
        }
        keyguard.requestDismissKeyguard(this, new KeyguardManager.KeyguardDismissCallback() {
            @Override
            public void onDismissSucceeded() {
                then.run();
            }
        });
    }

    // ---- views ----------------------------------------------------------------------------------

    private LinearLayout column(String name, String avatar) {
        ScrollView scroll = new ScrollView(this);
        scroll.setFillViewport(true);
        scroll.setFitsSystemWindows(true);
        scroll.setBackgroundColor(BACKGROUND);
        LinearLayout column = new LinearLayout(this);
        column.setOrientation(LinearLayout.VERTICAL);
        column.setGravity(Gravity.CENTER_HORIZONTAL);
        column.setPadding(dp(24), dp(48), dp(24), dp(32));
        scroll.addView(column);
        boolean nameless = !calls.named(true);
        Bitmap picture = nameless ? null : Shortcuts.picture(avatar);
        if (picture != null) {
            ImageView view = new ImageView(this);
            view.setImageBitmap(picture);
            view.setScaleType(ImageView.ScaleType.CENTER_CROP);
            view.setOutlineProvider(new ViewOutlineProvider() {
                @Override
                public void getOutline(View v, Outline outline) {
                    outline.setOval(0, 0, v.getWidth(), v.getHeight());
                }
            });
            view.setClipToOutline(true);
            column.addView(view, new LinearLayout.LayoutParams(dp(96), dp(96)));
        }
        column.addView(line(nameless ? "Zalo" : name, 28));
        setContentView(scroll);
        return column;
    }

    private TextView line(String text, int sp) {
        TextView view = new TextView(this);
        view.setText(text);
        style(view, sp);
        return view;
    }

    private void style(TextView view, int sp) {
        view.setTextSize(sp);
        view.setTextColor(TEXT);
        view.setGravity(Gravity.CENTER);
        view.setPadding(0, dp(8), 0, 0);
    }

    private void space(LinearLayout column) {
        column.addView(new View(this), new LinearLayout.LayoutParams(1, 0, 1));
    }

    private LinearLayout row(LinearLayout column) {
        LinearLayout row = new LinearLayout(this);
        row.setGravity(Gravity.CENTER);
        column.addView(row, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT));
        return row;
    }

    private void button(LinearLayout row, String text, int color, View.OnClickListener then) {
        Button button = new Button(this);
        button.setText(text);
        button.setAllCaps(false);
        button.setTextColor(Color.WHITE);
        button.setMinHeight(dp(64));
        GradientDrawable shape = new GradientDrawable();
        shape.setColor(color);
        shape.setCornerRadius(dp(32));
        button.setBackground(shape);
        button.setPadding(dp(16), dp(8), dp(16), dp(8));
        button.setOnClickListener(then);
        LinearLayout.LayoutParams size = new LinearLayout.LayoutParams(
                0, LinearLayout.LayoutParams.WRAP_CONTENT, 1);
        size.setMargins(dp(8), dp(8), dp(8), dp(8));
        row.addView(button, size);
    }

    private int dp(int value) {
        return Math.round(value * getResources().getDisplayMetrics().density);
    }
}
