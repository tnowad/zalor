package io.github.tnowad.zalor;

import android.annotation.SuppressLint;
import android.annotation.TargetApi;
import android.app.KeyguardManager;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.res.TypedArray;
import android.graphics.Insets;
import android.graphics.PixelFormat;
import android.graphics.drawable.GradientDrawable;
import android.os.Build;
import android.os.PowerManager;
import android.text.TextUtils;
import android.util.Log;
import android.view.ContextThemeWrapper;
import android.view.Gravity;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowInsets;
import android.view.WindowManager;
import android.widget.Button;
import android.widget.FrameLayout;
import android.widget.ImageButton;
import android.widget.LinearLayout;
import android.widget.TextView;
import android.window.OnBackInvokedCallback;
import android.window.OnBackInvokedDispatcher;

import java.util.List;

/**
 * An opened head: one focusable overlay window over the whole screen, with the heads in a row
 * and the chat below them ({@link HeadPanel}). Back, a tap beside it, Home and the screen going
 * off close it. It can stand aside (taken off the screen, the chat kept) for a picker or the
 * call screen. Main thread only.
 */
final class HeadWindow {
    /** What the window asks of ChatHeads. */
    interface Owner extends ChatHeadView.Actions {
        void collapse();

        void open(String conv);

        void openInApp(String conv);

        boolean collapsesOnScreenOff();
    }

    /** Why it stands aside. */
    static final int PICKER = 1;
    static final int CALL = 2;

    private static final String TAG = "zalor-heads";
    /** A chat not drawn by then gets a button that opens it in the app. */
    private static final long DRAWN_WITHIN = 6000;
    /** With less room than this (a small screen on its side, the keyboard up) the row and the
     *  title make way for the chat. */
    private static final int ROOMY_DP = 420;

    final String conv;
    private final Owner owner;
    private final Context context;
    private final WindowManager windows;
    private final float density;
    private final Root root;
    private final LinearLayout column;
    private final LinearLayout row;
    private final LinearLayout title;
    private final TextView name;
    private final ImageButton inApp;
    private final ImageButton close;
    private final FrameLayout body;
    private final HeadPanel panel = new SurfacePanel();
    /** Where the app's file and clipboard actions go while the panel is in front. */
    private final HeadFiles files;
    private final Runnable offerApp;
    private Button offer;
    private final BroadcastReceiver system = new BroadcastReceiver() {
        @Override
        public void onReceive(Context from, Intent intent) {
            system(intent.getAction());
        }
    };
    private int aside;
    private boolean added;
    private boolean drawn;
    private String inAppLabel = "";
    /** Something is open inside the chat, the call question for one. */
    private boolean asking;
    private boolean receiving;
    private boolean released;
    private Object back;

    HeadWindow(Context windowContext, WindowManager windows, String conv, Owner owner) {
        this.conv = conv;
        this.owner = owner;
        this.windows = windows;
        context = new ContextThemeWrapper(windowContext, R.style.Theme_Bubble);
        density = context.getResources().getDisplayMetrics().density;
        files = new HeadFiles(windowContext.getApplicationContext());
        offerApp = () -> offer();

        root = new Root(context);
        // No touch goes to a button or the chat while another window covers that spot.
        root.setFilterTouchesWhenObscured(true);
        root.setBackgroundColor(0x99000000);
        root.setOnClickListener(v -> owner.collapse());
        root.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);

        column = new LinearLayout(context);
        column.setOrientation(LinearLayout.VERTICAL);
        root.addView(column, match());

        row = new LinearLayout(context);
        row.setGravity(Gravity.END);
        column.addView(row, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        LinearLayout card = new LinearLayout(context);
        card.setOrientation(LinearLayout.VERTICAL);
        // Takes its taps: only those beside it close the panel.
        card.setClickable(true);
        card.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        GradientDrawable paper = new GradientDrawable();
        paper.setColor(colour(android.R.attr.colorBackground));
        paper.setCornerRadius(12 * density);
        card.setBackground(paper);
        column.addView(card, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, 0, 1));

        title = new LinearLayout(context);
        title.setGravity(Gravity.CENTER_VERTICAL);
        title.setPadding(px(12), 0, 0, 0);
        name = new TextView(context);
        name.setTextSize(18);
        name.setSingleLine();
        name.setEllipsize(TextUtils.TruncateAt.END);
        if (Build.VERSION.SDK_INT >= 28) {
            name.setAccessibilityHeading(true);
        }
        title.addView(name, new LinearLayout.LayoutParams(
                0, ViewGroup.LayoutParams.WRAP_CONTENT, 1));
        inApp = button(android.R.drawable.ic_menu_view);
        inApp.setOnClickListener(v -> owner.openInApp(conv));
        title.addView(inApp);
        close = button(android.R.drawable.ic_menu_close_clear_cancel);
        close.setOnClickListener(v -> owner.collapse());
        title.addView(close);
        card.addView(title);

        body = new FrameLayout(context);
        card.addView(body, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, 0, 1));

        if (Build.VERSION.SDK_INT >= 30) {
            root.setOnApplyWindowInsetsListener((v, insets) -> {
                pad(insets);
                return WindowInsets.CONSUMED;
            });
        }
    }

    private static FrameLayout.LayoutParams match() {
        return new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT);
    }

    private int px(int dp) {
        return Math.round(dp * density);
    }

    private int colour(int attribute) {
        TypedArray values = context.obtainStyledAttributes(new int[] {attribute});
        int colour = values.getColor(0, 0xFF808080);
        values.recycle();
        return colour;
    }

    private ImageButton button(int icon) {
        ImageButton button = new ImageButton(context);
        button.setImageResource(icon);
        button.setBackgroundResource(0);
        button.setColorFilter(colour(android.R.attr.textColorPrimary));
        button.setMinimumWidth(px(48));
        button.setMinimumHeight(px(48));
        return button;
    }

    @TargetApi(30)
    private void pad(WindowInsets insets) {
        Insets taken = insets.getInsets(WindowInsets.Type.systemBars()
                | WindowInsets.Type.displayCutout() | WindowInsets.Type.ime());
        column.setPadding(taken.left + px(4), taken.top + px(4), taken.right + px(4),
                taken.bottom + px(4));
    }

    /** Puts the window up with conv's chat. False where either cannot be had. */
    boolean show(String account) {
        View chat = panel.open(context, account, conv, new HeadPanel.Listener() {
            @Override
            public void shown() {
                drawn = true;
                root.removeCallbacks(offerApp);
                withdraw();
            }

            @Override
            public void closed() {
                if (!released) {
                    owner.collapse();
                }
            }

            @Override
            public void failed() {
                if (!released) {
                    owner.openInApp(conv);
                }
            }

            @Override
            public void backChanged(boolean can) {
                asking = can;
            }

            @Override
            public void openedApp() {
                if (!released) {
                    owner.collapse();
                }
            }
        });
        if (chat == null) {
            return false;
        }
        body.addView(chat, match());
        add();
        if (!added) {
            release();
            return false;
        }
        listen();
        return true;
    }

    /** The heads in the row, the opened one among them, and the words for them. */
    void heads(List<ChatHeads.Head> heads, String[] labels) {
        row.removeAllViews();
        for (ChatHeads.Head head : heads) {
            ChatHeadView view = new ChatHeadView(context, head.conv, owner);
            boolean opened = head.conv.equals(conv);
            view.show(head.name, head.avatar, head.unread, ChatHeads.describe(head, labels),
                    labels[2], labels[3]);
            view.setSelected(opened);
            view.setAlpha(opened ? 1 : 0.6f);
            view.setOnClickListener(v -> {
                if (opened) {
                    owner.collapse();
                } else {
                    owner.open(head.conv);
                }
            });
            row.addView(view);
            if (opened) {
                name.setText(head.name);
            }
        }
        inAppLabel = labels[5];
        inApp.setContentDescription(labels[5]);
        close.setContentDescription(labels[6]);
    }

    /**
     * The chat is still blank. It may only be slow, so nothing is opened by itself: a button
     * offers the app, and goes when the chat is drawn.
     */
    private void offer() {
        if (released || drawn || offer != null) {
            return;
        }
        Log.w(TAG, "the chat is not drawn yet");
        offer = new Button(context);
        offer.setText(inAppLabel);
        offer.setOnClickListener(v -> owner.openInApp(conv));
        body.addView(offer, new FrameLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT, Gravity.CENTER));
    }

    private void withdraw() {
        if (offer != null) {
            body.removeView(offer);
            offer = null;
        }
    }

    /** Stands aside for reason, or with false no longer does. */
    void aside(int reason, boolean on) {
        aside = on ? aside | reason : aside & ~reason;
        if (released) {
            return;
        }
        if (aside != 0) {
            remove();
        } else {
            add();
            if (!added) {
                owner.collapse();
            }
        }
    }

    /** The system is short of memory. */
    void trim() {
        panel.trim();
    }

    void release() {
        if (released) {
            return;
        }
        released = true;
        if (receiving) {
            context.getApplicationContext().unregisterReceiver(system);
        }
        remove();
        panel.close();
    }

    private void add() {
        if (added) {
            return;
        }
        int flags = WindowManager.LayoutParams.FLAG_HARDWARE_ACCELERATED;
        if (Build.VERSION.SDK_INT >= 30) {
            flags |= WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN;
        }
        WindowManager.LayoutParams at = new WindowManager.LayoutParams(
                WindowManager.LayoutParams.MATCH_PARENT, WindowManager.LayoutParams.MATCH_PARENT,
                WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY, flags,
                PixelFormat.TRANSLUCENT);
        at.softInputMode = WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE
                | WindowManager.LayoutParams.SOFT_INPUT_STATE_UNCHANGED;
        if (Build.VERSION.SDK_INT >= 30) {
            // The insets, the keyboard's too, become padding (pad).
            at.setFitInsetsTypes(0);
            at.layoutInDisplayCutoutMode =
                    WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS;
        }
        try {
            windows.addView(root, at);
        } catch (RuntimeException e) {
            Log.w(TAG, "cannot open the panel", e);
            return;
        }
        added = true;
        if (!drawn) {
            root.postDelayed(offerApp, DRAWN_WITHIN);
        }
    }

    private void remove() {
        if (!added) {
            return;
        }
        added = false;
        root.removeCallbacks(offerApp);
        front(false);
        try {
            windows.removeViewImmediate(root);
        } catch (IllegalArgumentException e) {
            // Already gone with its token.
        }
    }

    // ---- What closes it, and whether it is looked at -------------------------------------------

    @SuppressLint("UnspecifiedRegisterReceiverFlag")
    private void listen() {
        IntentFilter filter = new IntentFilter(Intent.ACTION_SCREEN_OFF);
        filter.addAction(Intent.ACTION_USER_PRESENT);
        filter.addAction(Intent.ACTION_SCREEN_ON);
        // Home and recents, as far as the system still says.
        filter.addAction(Intent.ACTION_CLOSE_SYSTEM_DIALOGS);
        if (Build.VERSION.SDK_INT >= 33) {
            context.getApplicationContext()
                    .registerReceiver(system, filter, Context.RECEIVER_NOT_EXPORTED);
        } else {
            context.getApplicationContext().registerReceiver(system, filter);
        }
        receiving = true;
    }

    private void system(String action) {
        if (released) {
            return;
        }
        if (Intent.ACTION_CLOSE_SYSTEM_DIALOGS.equals(action)) {
            if (aside == 0) {
                owner.collapse();
            }
        } else if (Intent.ACTION_SCREEN_OFF.equals(action)) {
            // Not while a picker is up: its answer is for this chat.
            if (aside == 0 && owner.collapsesOnScreenOff()) {
                owner.collapse();
            } else {
                front(false);
            }
        } else {
            look();
        }
    }

    /** Read only while it is on a screen that is on and unlocked, and has the focus. */
    private void look() {
        PowerManager power = context.getSystemService(PowerManager.class);
        KeyguardManager keyguard = context.getSystemService(KeyguardManager.class);
        front(added && root.hasWindowFocus() && power.isInteractive()
                && !keyguard.isKeyguardLocked());
    }

    private void front(boolean focused) {
        ChatHeads.front(files, focused);
        panel.front(focused);
    }

    private void back() {
        if (!panel.back()) {
            owner.collapse();
        }
    }

    @TargetApi(33)
    private void catchBack(boolean on) {
        OnBackInvokedDispatcher dispatcher = root.findOnBackInvokedDispatcher();
        if (dispatcher == null) {
            return;
        }
        if (on) {
            OnBackInvokedCallback callback = this::back;
            dispatcher.registerOnBackInvokedCallback(
                    OnBackInvokedDispatcher.PRIORITY_DEFAULT, callback);
            back = callback;
        } else if (back != null) {
            dispatcher.unregisterOnBackInvokedCallback((OnBackInvokedCallback) back);
            back = null;
        }
    }

    private final class Root extends FrameLayout {
        Root(Context context) {
            super(context);
        }

        @Override
        protected void onAttachedToWindow() {
            super.onAttachedToWindow();
            if (Build.VERSION.SDK_INT >= 33) {
                catchBack(true);
            }
        }

        @Override
        protected void onDetachedFromWindow() {
            if (Build.VERSION.SDK_INT >= 33) {
                catchBack(false);
            }
            super.onDetachedFromWindow();
        }

        /**
         * While something is open in the chat (the question before a call is one), a window
         * over any part of the panel is enough: it could hide what is being asked.
         */
        @Override
        public boolean onFilterTouchEventForSecurity(MotionEvent event) {
            if (asking && Build.VERSION.SDK_INT >= 29
                    && (event.getFlags() & MotionEvent.FLAG_WINDOW_IS_PARTIALLY_OBSCURED) != 0) {
                return false;
            }
            return super.onFilterTouchEventForSecurity(event);
        }

        @Override
        public boolean dispatchKeyEvent(KeyEvent event) {
            if (event.getKeyCode() == KeyEvent.KEYCODE_BACK
                    || event.getKeyCode() == KeyEvent.KEYCODE_ESCAPE) {
                if (event.getAction() == KeyEvent.ACTION_UP && !event.isCanceled()) {
                    back();
                }
                return true;
            }
            return super.dispatchKeyEvent(event);
        }

        @Override
        public void onWindowFocusChanged(boolean focused) {
            super.onWindowFocusChanged(focused);
            look();
        }

        @Override
        protected void onMeasure(int width, int height) {
            int room = MeasureSpec.getSize(height)
                    - column.getPaddingTop() - column.getPaddingBottom();
            int visibility = room < px(ROOMY_DP) ? GONE : VISIBLE;
            row.setVisibility(visibility);
            title.setVisibility(visibility);
            super.onMeasure(width, height);
        }
    }
}
