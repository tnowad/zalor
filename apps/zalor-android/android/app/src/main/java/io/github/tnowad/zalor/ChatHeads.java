package io.github.tnowad.zalor;

import android.animation.ValueAnimator;
import android.annotation.SuppressLint;
import android.annotation.TargetApi;
import android.app.ActivityOptions;
import android.app.AppOpsManager;
import android.app.PendingIntent;
import android.content.ComponentCallbacks2;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.res.Configuration;
import android.graphics.Insets;
import android.graphics.PixelFormat;
import android.graphics.Point;
import android.graphics.Rect;
import android.graphics.drawable.GradientDrawable;
import android.hardware.display.DisplayManager;
import android.net.Uri;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.provider.Settings;
import android.util.Log;
import android.view.Display;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.VelocityTracker;
import android.view.View;
import android.view.ViewConfiguration;
import android.view.WindowInsets;
import android.view.WindowManager;
import android.view.WindowMetrics;
import android.view.animation.OvershootInterpolator;
import android.widget.TextView;

import java.util.ArrayList;
import java.util.List;

/**
 * Chat heads over other apps: a column of up to three {@link ChatHeadView}s at one edge, in
 * overlay windows of their own that take no focus, and one of them opened ({@link HeadWindow}). Which chats have one is the Rust side's to
 * say (zalor_ui::chat_heads); whether they show now is {@link HeadRules}'. The process that draws
 * them is held by DeliveryService; nothing here starts one.
 *
 * <p>The windows are touched on the main thread only.
 */
public final class ChatHeads implements HeadWindow.Owner, ComponentCallbacks2 {
    private static final String TAG = "zalor-heads";
    private static final String PREFERENCES = "chat_heads";
    private static final String ENABLED = "enabled";
    private static final String DIRECT = "direct";
    private static final String PERMITTED_ONCE = "permitted_once";
    private static final String COLLAPSE = "collapse_on_screen_off";
    private static final String SIDE = "side";
    private static final String HEIGHT = "height";

    // Bits of status(), shared with notify/heads.rs.
    private static final int ON = 1;
    private static final int PERMITTED = 2;
    private static final int DIRECT_TOO = 4;
    private static final int PASSCODE = 8;
    private static final int RESTRICTED_HELP = 16;
    private static final int COLLAPSE_ON_OFF = 32;

    private static final int GAP_DP = 8;
    private static final int TARGET_DP = 64;
    private static final int CAPTURE_DP = 80;
    private static final int FLING_DP_PER_SECOND = 800;

    private static ChatHeads instance;
    /** A screen of zalor is resumed: the app itself, or the incoming call screen. */
    private static boolean inFront;
    /** That screen is the app itself. */
    private static boolean appInFront;
    /** There are heads, shown or waiting for the app to be left. */
    private static volatile boolean wanted;

    /** From any thread. */
    static boolean any() {
        return wanted;
    }

    private static native void nativeAttach(ChatHeads heads);
    private static native void nativeDismissed(String conv);
    /** The chat of the opened head, or empty: a new head never pushes it out. */
    private static native void nativeOpened(String conv);
    private static native void nativeFront(HeadFiles files, boolean front);

    static final class Head {
        final String conv;
        final String name;
        final String avatar;
        final int unread;

        Head(String conv, String name, String avatar, int unread) {
            this.conv = conv;
            this.name = name;
            this.avatar = avatar;
            this.unread = unread;
        }
    }

    private static final class Window {
        final ChatHeadView view;
        final WindowManager.LayoutParams at;
        ValueAnimator moving;

        Window(ChatHeadView view, WindowManager.LayoutParams at) {
            this.view = view;
            this.at = at;
        }
    }

    private final Context context;
    private final Handler main = new Handler(Looper.getMainLooper());
    /** For overlay windows: from Android 11 its metrics are those of such a window. */
    private final Context windowContext;
    private final WindowManager windows;
    private final float density;

    /** The heads wanted, the newest first. Main thread. */
    private final List<Head> heads = new ArrayList<>();
    /** Those on the screen, in the same order. */
    private final List<Window> shown = new ArrayList<>();
    /** The opened head's window, or null while all are collapsed. */
    private HeadWindow opened;
    /** Whose chats the heads are. */
    private String account;
    /** As notify/heads.rs lists them. */
    private String[] labels = {"{name}", "{name} {n}", "", "", "", "", ""};
    private View target;
    private boolean dragging;
    private boolean replacing;

    private ChatHeads(Context app) {
        context = app;
        if (Build.VERSION.SDK_INT >= 30) {
            Display display = app.getSystemService(DisplayManager.class)
                    .getDisplay(Display.DEFAULT_DISPLAY);
            windowContext = app.createDisplayContext(display).createWindowContext(
                    WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY, null);
        } else {
            windowContext = app;
        }
        windows = windowContext.getSystemService(WindowManager.class);
        density = app.getResources().getDisplayMetrics().density;
    }

    /** Once for the process, from whoever loaded the native library: the activity or a service. */
    static synchronized void attach(Context context) {
        if (instance != null) {
            return;
        }
        instance = new ChatHeads(context.getApplicationContext());
        instance.watch();
        nativeAttach(instance);
    }

    /** Null until the native library is attached. */
    static synchronized ChatHeads running() {
        return instance;
    }

    private static SharedPreferences preferences(Context context) {
        return context.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE);
    }

    private SharedPreferences preferences() {
        return preferences(context);
    }

    // ---- what the settings and the other classes ask ----------------------------------------

    /** Whether heads stand in for bubbles now (Notify posts no BubbleMetadata then). */
    static boolean replacesBubbles(Context context) {
        return HeadRules.replacesBubbles(preferences(context).getBoolean(ENABLED, false),
                Settings.canDrawOverlays(context), Guard.locks(context));
    }

    /** The settings as bits. Notices here that the permission was taken away. */
    public int status() {
        SharedPreferences p = preferences();
        boolean enabled = p.getBoolean(ENABLED, false);
        boolean permitted = Settings.canDrawOverlays(context);
        if (HeadRules.revoked(enabled, permitted, p.getBoolean(PERMITTED_ONCE, false))) {
            enabled = false;
            p.edit().putBoolean(ENABLED, false).putBoolean(PERMITTED_ONCE, false).apply();
        } else if (enabled && permitted && !p.getBoolean(PERMITTED_ONCE, false)) {
            p.edit().putBoolean(PERMITTED_ONCE, true).apply();
        }
        return (enabled ? ON : 0)
                | (permitted ? PERMITTED : 0)
                | (p.getBoolean(DIRECT, false) ? DIRECT_TOO : 0)
                | (Guard.locks(context) ? PASSCODE : 0)
                // Restricted settings came with Android 13.
                | (Build.VERSION.SDK_INT >= 33 ? RESTRICTED_HELP : 0)
                | (collapsesOnScreenOff() ? COLLAPSE_ON_OFF : 0);
    }

    public void setEnabled(boolean on) {
        preferences().edit().putBoolean(ENABLED, on).putBoolean(PERMITTED_ONCE, false).apply();
        main.post(this::sync);
    }

    public void setDirect(boolean on) {
        preferences().edit().putBoolean(DIRECT, on).apply();
    }

    public void setCollapse(boolean on) {
        preferences().edit().putBoolean(COLLAPSE, on).apply();
    }

    @Override
    public boolean collapsesOnScreenOff() {
        return preferences().getBoolean(COLLAPSE, true);
    }

    /** "Display over other apps"; from Android 11 the system shows its list of apps. */
    public void allow() {
        settings(Settings.ACTION_MANAGE_OVERLAY_PERMISSION);
    }

    /** Where restricted settings are allowed (the three dots). */
    public void appInfo() {
        settings(Settings.ACTION_APPLICATION_DETAILS_SETTINGS);
    }

    private void settings(String action) {
        Intent intent = new Intent(action,
                Uri.fromParts("package", context.getPackageName(), null))
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        try {
            context.startActivity(intent);
        } catch (RuntimeException e) {
            Log.w(TAG, "no such settings screen", e);
        }
    }

    // ---- which heads, and whether they show --------------------------------------------------

    /** The heads there are to be, the newest last. Any thread. */
    public void update(String owner, String[] convs, String[] names, String[] avatars,
            int[] unread, String[] words) {
        List<Head> wanted = new ArrayList<>(convs.length);
        for (int i = convs.length - 1; i >= 0; i--) {
            wanted.add(new Head(convs[i], names[i], avatars[i], unread[i]));
        }
        main.post(() -> {
            account = owner.isEmpty() ? null : owner;
            labels = words;
            heads.clear();
            heads.addAll(wanted);
            sync();
        });
    }

    /** A screen of zalor was resumed or left. */
    static void inFront(boolean front, boolean app) {
        inFront = front;
        appInFront = app;
        ChatHeads it = running();
        if (it != null) {
            it.main.post(it::sync);
        }
    }

    /** A chat that was hidden or is gone: at once, whatever the Rust side says next. */
    static void remove(String conv) {
        ChatHeads it = running();
        if (it != null) {
            it.main.post(() -> {
                it.heads.removeIf(head -> head.conv.equals(conv));
                it.sync();
            });
        }
    }

    /**
     * The trampoline's screens came or went: the opened chat makes way while one is up. Read from
     * the screens themselves, so that nothing can leave the chat set aside.
     */
    static void standAside() {
        ChatHeads it = running();
        if (it != null) {
            it.main.post(() -> {
                if (it.opened != null) {
                    it.opened.aside(HeadWindow.PICKER, HeadTrampolineActivity.up());
                }
                it.sync();
            });
        }
    }

    /** Another app was opened from the panel. */
    static void collapsePanel() {
        ChatHeads it = running();
        if (it != null) {
            it.main.post(it::collapse);
        }
    }

    /** The panel with files came to the front, or left (platform.rs). */
    static void front(HeadFiles files, boolean front) {
        nativeFront(files, front);
    }

    /** A passcode was set, or "Disconnect". */
    static void removeAll() {
        ChatHeads it = running();
        if (it != null) {
            it.main.post(() -> {
                it.heads.clear();
                it.sync();
            });
        }
    }

    /** Puts on the screen what the rules allow of what is wanted. */
    private void sync() {
        boolean enabled = preferences().getBoolean(ENABLED, false);
        boolean permitted = Settings.canDrawOverlays(context);
        boolean passcode = Guard.locks(context);
        boolean replaces = HeadRules.replacesBubbles(enabled, permitted, passcode);
        if (replaces && !replacing) {
            Notify notify = Notify.get();
            if (notify != null) {
                notify.dropBubbles();
            }
        }
        replacing = replaces;
        if (passcode || !enabled) {
            heads.clear();
        }
        boolean had = wanted;
        wanted = replaces && !heads.isEmpty();
        if (had && !wanted) {
            BubbleActivity.viewClosed();
        }
        if (!replaces || heads.isEmpty() || appInFront) {
            release();
        }
        if (opened != null) {
            if (heads.stream().noneMatch(head -> head.conv.equals(opened.conv))) {
                release();
            } else {
                opened.heads(heads, labels);
                // Over the call screen the panel waits.
                opened.aside(HeadWindow.CALL, inFront);
            }
        }
        // While a picker is up the small heads stay: a tap on one is the way back.
        if (HeadRules.panelCoversHeads(opened != null, HeadTrampolineActivity.up(), inFront)
                || !HeadRules.shows(enabled, permitted, passcode, inFront) || heads.isEmpty()) {
            takeDown();
            return;
        }
        List<Window> before = new ArrayList<>(shown);
        shown.clear();
        for (Head head : heads) {
            Window window = null;
            for (Window old : before) {
                if (old.view.conv.equals(head.conv)) {
                    window = old;
                }
            }
            if (window == null) {
                window = add(head.conv);
                if (window == null) {
                    before.forEach(this::drop);
                    takeDown();
                    return;
                }
            } else {
                before.remove(window);
            }
            window.view.show(head.name, head.avatar, head.unread, describe(head, labels),
                    labels[2], labels[3]);
            shown.add(window);
        }
        if (dragging && !before.isEmpty()) {
            // The head under the finger may be one of them, and then no lift is reported.
            dragging = false;
            hideTarget();
        }
        before.forEach(this::drop);
        if (!dragging) {
            settle(false);
        }
    }

    /** What a screen reader says of a head. */
    static String describe(Head head, String[] labels) {
        String words = head.unread > 0 ? labels[1] : labels[0];
        return words.replace("{n}", String.valueOf(head.unread)).replace("{name}", head.name);
    }

    private WindowManager.LayoutParams params(int flags) {
        WindowManager.LayoutParams at = new WindowManager.LayoutParams(
                WindowManager.LayoutParams.WRAP_CONTENT, WindowManager.LayoutParams.WRAP_CONTENT,
                WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
                flags | WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE
                        | WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN
                        | WindowManager.LayoutParams.FLAG_LAYOUT_NO_LIMITS,
                PixelFormat.TRANSLUCENT);
        at.gravity = Gravity.TOP | Gravity.LEFT;
        if (Build.VERSION.SDK_INT >= 30) {
            // Positions are the screen's; bounds() keeps clear of the bars.
            at.setFitInsetsTypes(0);
        }
        return at;
    }

    /** Null where the system refuses the window. */
    private Window add(String conv) {
        ChatHeadView view = new ChatHeadView(windowContext, conv, this);
        WindowManager.LayoutParams at = params(0);
        Window window = new Window(view, at);
        view.setOnTouchListener(drag(window));
        view.setOnClickListener(v -> open(conv));
        Rect bounds = bounds();
        at.x = HeadRules.x(side(), bounds.width(), size());
        at.y = HeadRules.y(height(), bounds.top, bounds.bottom, size());
        try {
            windows.addView(view, at);
        } catch (RuntimeException e) {
            Log.w(TAG, "cannot show a chat head", e);
            return null;
        }
        return window;
    }

    private void drop(Window window) {
        if (window.moving != null) {
            window.moving.cancel();
        }
        try {
            windows.removeViewImmediate(window.view);
        } catch (IllegalArgumentException e) {
            // Already gone with its token.
        }
    }

    private void takeDown() {
        shown.forEach(this::drop);
        shown.clear();
        dragging = false;
        hideTarget();
    }

    /** Opens conv's chat under the heads; in the app where that cannot be done. */
    @Override
    public void open(String conv) {
        // A picker left behind (Home) is given up: its chat comes back, or makes way for this one.
        boolean waiting = HeadTrampolineActivity.up();
        HeadTrampolineActivity.abandon();
        if (waiting && opened != null && opened.conv.equals(conv)) {
            opened.aside(HeadWindow.PICKER, false);
            sync();
            return;
        }
        release();
        HeadWindow window = new HeadWindow(windowContext, windows, conv, this);
        if (!window.show(account)) {
            openInApp(conv);
            return;
        }
        opened = window;
        nativeOpened(conv);
        sync();
    }

    @Override
    public void collapse() {
        if (opened != null) {
            release();
            sync();
        }
    }

    /** Lets go of the opened chat without looking at what is to show instead. */
    private void release() {
        if (opened != null) {
            HeadWindow window = opened;
            opened = null;
            window.release();
            HeadTrampolineActivity.abandon();
            nativeOpened("");
        }
    }

    @Override
    public void openInApp(String conv) {
        collapse();
        Notify notify = Notify.get();
        if (notify == null) {
            return;
        }
        PendingIntent open = notify.openIntent(conv);
        try {
            if (Build.VERSION.SDK_INT >= 34) {
                ActivityOptions options = ActivityOptions.makeBasic();
                allowFromBackground(options);
                open.send(context, 0, null, null, null, null, options.toBundle());
            } else {
                open.send();
            }
        } catch (PendingIntent.CanceledException e) {
            Log.w(TAG, "cannot open the chat", e);
        }
    }

    /** The overlay permission allows the start; the sender still has to ask for it. */
    @TargetApi(34)
    @SuppressWarnings("deprecation")
    private static void allowFromBackground(ActivityOptions options) {
        options.setPendingIntentBackgroundActivityStartMode(
                ActivityOptions.MODE_BACKGROUND_ACTIVITY_START_ALLOWED);
    }

    /** The user closed this one. */
    @Override
    public void dismiss(String conv) {
        nativeDismissed(conv);
        heads.removeIf(head -> head.conv.equals(conv));
        sync();
    }

    @Override
    public void otherSide() {
        preferences().edit()
                .putInt(SIDE, side() == HeadRules.LEFT ? HeadRules.RIGHT : HeadRules.LEFT)
                .apply();
        settle(true);
    }

    // ---- where they are ----------------------------------------------------------------------

    private int side() {
        return preferences().getInt(SIDE, HeadRules.RIGHT);
    }

    private float height() {
        return preferences().getFloat(HEIGHT, 0.25f);
    }

    private int size() {
        return Math.round(ChatHeadView.SIZE_DP * density);
    }

    private int gap() {
        return Math.round(GAP_DP * density);
    }

    /** The room heads may take: the screen less its bars and cutout. */
    private Rect bounds() {
        if (Build.VERSION.SDK_INT >= 30) {
            WindowMetrics metrics = windows.getCurrentWindowMetrics();
            Insets bars = metrics.getWindowInsets().getInsetsIgnoringVisibility(
                    WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout());
            Rect screen = metrics.getBounds();
            return new Rect(0, bars.top, screen.width(), screen.height() - bars.bottom);
        }
        return legacyBounds();
    }

    @SuppressWarnings("deprecation")
    private Rect legacyBounds() {
        Point size = new Point();
        windows.getDefaultDisplay().getSize(size);
        return new Rect(0, Math.round(24 * density), size.x, size.y);
    }

    /** Takes every head to its place in the column at the saved edge and height. */
    private void settle(boolean animate) {
        Rect bounds = bounds();
        int size = size();
        int gap = gap();
        int side = side();
        int top = HeadRules.columnTop(HeadRules.y(height(), bounds.top, bounds.bottom, size),
                shown.size(), size, gap, bounds.top, bounds.bottom);
        for (int i = 0; i < shown.size(); i++) {
            Window window = shown.get(i);
            window.view.side(side);
            move(window, HeadRules.x(side, bounds.width(), size),
                    HeadRules.top(top, i, size, gap), animate);
        }
    }

    private void move(Window window, int x, int y, boolean animate) {
        if (window.moving != null) {
            window.moving.cancel();
            window.moving = null;
        }
        if (!animate) {
            place(window, x, y);
            return;
        }
        int fromX = window.at.x;
        int fromY = window.at.y;
        // The system's animator scale applies: with animations off this is one step.
        ValueAnimator spring = ValueAnimator.ofFloat(0, 1).setDuration(250);
        spring.setInterpolator(new OvershootInterpolator());
        spring.addUpdateListener(a -> {
            float t = (float) a.getAnimatedValue();
            place(window, fromX + Math.round((x - fromX) * t),
                    fromY + Math.round((y - fromY) * t));
        });
        window.moving = spring;
        spring.start();
    }

    private void place(Window window, int x, int y) {
        window.at.x = x;
        window.at.y = y;
        // The parent is set by addView at once; "attached to window" only a frame later.
        if (window.view.getParent() != null) {
            windows.updateViewLayout(window.view, window.at);
        }
    }

    // ---- dragging and the close target --------------------------------------------------------

    /** Dragging any head moves the column; dropped on the target, that head alone goes. */
    @SuppressLint("ClickableViewAccessibility")
    private View.OnTouchListener drag(Window window) {
        int slop = ViewConfiguration.get(context).getScaledTouchSlop();
        float[] down = new float[4];
        boolean[] state = new boolean[2]; // dragging, on the target
        VelocityTracker[] velocity = new VelocityTracker[1];
        return (v, e) -> {
            switch (e.getActionMasked()) {
                case MotionEvent.ACTION_DOWN:
                    down[0] = e.getRawX();
                    down[1] = e.getRawY();
                    down[2] = window.at.x;
                    down[3] = window.at.y;
                    state[0] = false;
                    state[1] = false;
                    velocity[0] = VelocityTracker.obtain();
                    break;
                case MotionEvent.ACTION_MOVE:
                    float dx = e.getRawX() - down[0];
                    float dy = e.getRawY() - down[1];
                    if (!state[0] && Math.hypot(dx, dy) <= slop) {
                        break;
                    }
                    state[0] = true;
                    dragging = true;
                    showTarget();
                    state[1] = follow(window, down[2] + dx, down[3] + dy);
                    break;
                case MotionEvent.ACTION_UP:
                case MotionEvent.ACTION_CANCEL:
                    boolean up = e.getActionMasked() == MotionEvent.ACTION_UP;
                    float speed = 0;
                    if (velocity[0] != null) {
                        track(velocity[0], e);
                        velocity[0].computeCurrentVelocity(1000);
                        speed = velocity[0].getXVelocity();
                        velocity[0].recycle();
                        velocity[0] = null;
                    }
                    if (!state[0]) {
                        if (up) {
                            v.performClick();
                        }
                        break;
                    }
                    dragging = false;
                    hideTarget();
                    if (up && state[1]) {
                        dismiss(window.view.conv);
                    } else {
                        release(window, speed);
                    }
                    break;
                default:
                    break;
            }
            if (velocity[0] != null) {
                track(velocity[0], e);
            }
            return true;
        };
    }

    /** In screen coordinates: the window moves under the finger. */
    private static void track(VelocityTracker tracker, MotionEvent e) {
        MotionEvent screen = MotionEvent.obtain(e);
        screen.setLocation(e.getRawX(), e.getRawY());
        tracker.addMovement(screen);
        screen.recycle();
    }

    /** Moves the column so that window is at (x, y). Returns whether the target takes it. */
    private boolean follow(Window window, float x, float y) {
        int size = size();
        Point centre = targetCentre();
        boolean captured = HeadRules.captured(x + size / 2f, y + size / 2f, centre.x, centre.y,
                CAPTURE_DP * density);
        int index = shown.indexOf(window);
        for (int i = 0; i < shown.size(); i++) {
            move(shown.get(i), Math.round(x), Math.round(y) + (i - index) * (size + gap()),
                    false);
        }
        if (captured) {
            place(window, centre.x - size / 2, centre.y - size / 2);
        }
        if (target != null) {
            target.setScaleX(captured ? 1.25f : 1);
            target.setScaleY(captured ? 1.25f : 1);
        }
        return captured;
    }

    private void release(Window window, float speed) {
        Rect bounds = bounds();
        int size = size();
        int index = Math.max(0, shown.indexOf(window));
        int side = HeadRules.side(window.at.x + size / 2f, bounds.width(), speed,
                FLING_DP_PER_SECOND * density);
        int top = window.at.y - index * (size + gap());
        preferences().edit()
                .putInt(SIDE, side)
                .putFloat(HEIGHT, HeadRules.fraction(top, bounds.top, bounds.bottom, size))
                .apply();
        settle(true);
    }

    private Point targetCentre() {
        Rect bounds = bounds();
        int half = Math.round(TARGET_DP * density) / 2;
        return new Point(bounds.width() / 2, bounds.bottom - half - Math.round(24 * density));
    }

    private void showTarget() {
        if (target != null) {
            return;
        }
        TextView view = new TextView(windowContext);
        view.setText("\u2715");
        view.setTextColor(0xFFFFFFFF);
        view.setTextSize(24);
        view.setGravity(Gravity.CENTER);
        view.setContentDescription(labels[4]);
        GradientDrawable round = new GradientDrawable();
        round.setShape(GradientDrawable.OVAL);
        round.setColor(0xCC202020);
        view.setBackground(round);
        WindowManager.LayoutParams at = params(WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE);
        at.width = Math.round(TARGET_DP * density);
        at.height = at.width;
        Point centre = targetCentre();
        at.x = centre.x - at.width / 2;
        at.y = centre.y - at.height / 2;
        try {
            windows.addView(view, at);
            target = view;
        } catch (RuntimeException e) {
            Log.w(TAG, "cannot show the close target", e);
        }
    }

    private void hideTarget() {
        if (target != null) {
            try {
                windows.removeViewImmediate(target);
            } catch (IllegalArgumentException e) {
                // Already gone with its token.
            }
            target = null;
        }
    }

    // ---- the system's changes ------------------------------------------------------------------

    private void watch() {
        context.registerComponentCallbacks(this);
        // The permission taken away while heads show. The answer can lag behind the notice.
        context.getSystemService(AppOpsManager.class).startWatchingMode(
                AppOpsManager.OPSTR_SYSTEM_ALERT_WINDOW, context.getPackageName(),
                (op, name) -> main.postDelayed(() -> {
                    status();
                    sync();
                }, 500));
    }

    /** Rotation, a fold, another display size: the same edge and share of the height. */
    @Override
    public void onConfigurationChanged(Configuration configuration) {
        main.post(() -> {
            dragging = false;
            hideTarget();
            settle(false);
        });
    }

    @Override
    public void onLowMemory() {}

    @Override
    public void onTrimMemory(int level) {
        // With the panel open there may be no activity to be told.
        if (opened != null && level >= TRIM_MEMORY_RUNNING_LOW) {
            opened.trim();
        }
    }
}
