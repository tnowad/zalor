package io.github.tnowad.zalor;

import android.app.Activity;
import android.content.Context;
import android.graphics.PixelFormat;
import android.graphics.Rect;
import android.hardware.input.InputManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.view.Gravity;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.PointerIcon;
import android.view.View;
import android.view.WindowManager;
import android.view.accessibility.AccessibilityEvent;
import android.view.accessibility.AccessibilityManager;
import android.view.accessibility.AccessibilityNodeInfo;
import android.view.accessibility.AccessibilityNodeProvider;

/**
 * An unseen window over the activity's, there only while a screen reader or a mouse is.
 *
 * NativeActivity gives the window's input queue to native code, which takes every hover and
 * button before any view sees it, and winit there knows touches only. A window of its own gets
 * the events the ordinary way: a screen reader explores its virtual views (A11yTree, filled by
 * crates/zalor-ui/src/platform/android_a11y.rs), and a mouse's hover, buttons and wheel go to
 * Rust. With neither, there is no such window and touches go to native code as before.
 */
final class InputLayer implements AccessibilityManager.AccessibilityStateChangeListener,
        AccessibilityManager.TouchExplorationStateChangeListener, InputManager.InputDeviceListener {
    // As in crates/zalor-ui/src/platform/pointer.rs.
    private static final int TOUCH_DOWN = 0;
    private static final int TOUCH_MOVE = 1;
    private static final int TOUCH_UP = 2;
    private static final int TOUCH_CANCEL = 3;
    private static final int MOUSE_MOVE = 4;
    private static final int MOUSE_DOWN = 5;
    private static final int MOUSE_UP = 6;
    private static final int MOUSE_GONE = 7;
    private static final int WHEEL = 8;

    // As in a11y_bridge.rs.
    private static final int ASK_CLICK = 0;
    private static final int ASK_LONG_CLICK = 1;
    private static final int ASK_FOCUS = 2;
    private static final int ASK_SET_TEXT = 3;
    private static final int ASK_SCROLL_FORWARD = 4;
    private static final int ASK_SCROLL_BACK = 5;
    private static final int ASK_SHOW = 6;

    private static final int HOST = AccessibilityNodeProvider.HOST_VIEW_ID;

    private static native void nativeReader(boolean on);

    private static native void nativeAsk(int id, int ask, String text);

    private static native void nativePointer(
            int kind, float x, float y, int id, float dx, float dy, int modifiers);

    /** Where a screen reader's reports go: Rust's main window, or a surface. */
    interface Sink {
        void reader(boolean on);

        void ask(int id, int ask, String text);
    }

    private Sink sink = new Sink() {
        @Override
        public void reader(boolean on) {
            nativeReader(on);
        }

        @Override
        public void ask(int id, int ask, String text) {
            nativeAsk(id, ask, text);
        }
    };
    private boolean embedded;

    private final Context context;
    private final Activity activity;
    private final ImeView ime;
    private final FileActions files;
    private final AccessibilityManager accessibility;
    private final InputManager inputs;
    private final A11yTree tree = new A11yTree();
    private final Handler main = new Handler(Looper.getMainLooper());
    private View layer;
    private boolean touchable;
    private boolean started;
    /** The layer's window relative to the activity's, in pixels. */
    private int offsetX;
    private int offsetY;
    private int accessibilityFocus = HOST;
    /** The view last asked to scroll, until the tree it moved arrives; -1 for none. */
    private int scrolled = -1;
    private int hovered = HOST;
    private int mouseButton;
    /** The gesture on the screen is a mouse's, or a stylus with its button held. */
    private boolean clicking;
    private int pointerIcon = PointerIcon.TYPE_ARROW;

    InputLayer(Activity activity, ImeView ime, FileActions files) {
        this((Context) activity, ime, files);
    }

    private InputLayer(Context context, ImeView ime, FileActions files) {
        this.context = context;
        // Null for a surface in a window of no activity: it has no layer to add.
        this.activity = context instanceof Activity ? (Activity) context : null;
        this.ime = ime;
        this.files = files;
        accessibility = context.getSystemService(AccessibilityManager.class);
        inputs = context.getSystemService(InputManager.class);
    }

    /** For a surface: offers the tree as `view`'s virtual views, with no window of its own. */
    static InputLayer embedded(Context context, ImeView ime, Sink sink, View view) {
        InputLayer at = new InputLayer(context, ime, null);
        at.sink = sink;
        at.embedded = true;
        at.layer = view;
        return at;
    }

    AccessibilityNodeProvider provider() {
        return new Provider();
    }

    void start() {
        accessibility.addAccessibilityStateChangeListener(this);
        accessibility.addTouchExplorationStateChangeListener(this);
        inputs.registerInputDeviceListener(this, main);
        started = true;
        // The window has a token only once it is on screen.
        if (embedded) {
            main.post(this::refresh);
        } else {
            activity.getWindow().getDecorView().post(this::refresh);
        }
    }

    void stop() {
        started = false;
        accessibility.removeAccessibilityStateChangeListener(this);
        accessibility.removeTouchExplorationStateChangeListener(this);
        inputs.unregisterInputDeviceListener(this);
        remove();
    }

    /** The app went out of view: what was on screen is not kept, it may be locked next. */
    void hide() {
        tree.clear();
        accessibilityFocus = HOST;
        hovered = HOST;
        if (layer != null) {
            changed();
        }
        // Rust sends the whole tree again when the reader is reported anew.
        sink.reader(false);
    }

    void show() {
        if (started) {
            refresh();
        }
    }

    @Override
    public void onAccessibilityStateChanged(boolean enabled) {
        refresh();
    }

    @Override
    public void onTouchExplorationStateChanged(boolean enabled) {
        refresh();
    }

    @Override
    public void onInputDeviceAdded(int id) {
        refresh();
    }

    @Override
    public void onInputDeviceRemoved(int id) {
        refresh();
    }

    @Override
    public void onInputDeviceChanged(int id) {
        refresh();
    }

    private boolean mouse() {
        for (int id : inputs.getInputDeviceIds()) {
            InputDevice device = inputs.getInputDevice(id);
            if (device != null && !device.isVirtual()
                    && device.supportsSource(InputDevice.SOURCE_MOUSE)) {
                return true;
            }
        }
        return false;
    }

    private void refresh() {
        if (!started || activity != null && activity.isFinishing()) {
            return;
        }
        boolean reader = accessibility.isEnabled();
        boolean mouse = !embedded && mouse();
        sink.reader(reader);
        if (!reader) {
            tree.clear();
        }
        if (embedded) {
            return;
        }
        boolean wantsTouch = accessibility.isTouchExplorationEnabled() || mouse;
        if (!reader && !mouse) {
            remove();
        } else if (layer == null) {
            add(wantsTouch);
        } else if (wantsTouch != touchable) {
            touchable = wantsTouch;
            activity.getWindowManager().updateViewLayout(layer, params());
        }
    }

    private WindowManager.LayoutParams params() {
        int flags = WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE
                // Under the soft keyboard, not over it.
                | WindowManager.LayoutParams.FLAG_ALT_FOCUSABLE_IM
                | WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL
                | WindowManager.LayoutParams.FLAG_LAYOUT_NO_LIMITS;
        if (!touchable) {
            flags |= WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE;
        }
        WindowManager.LayoutParams params = new WindowManager.LayoutParams(
                WindowManager.LayoutParams.MATCH_PARENT,
                WindowManager.LayoutParams.MATCH_PARENT,
                WindowManager.LayoutParams.TYPE_APPLICATION_PANEL,
                flags,
                PixelFormat.TRANSLUCENT);
        params.gravity = Gravity.TOP | Gravity.START;
        params.token = activity.getWindow().getDecorView().getWindowToken();
        params.setTitle("zalor");
        if (Build.VERSION.SDK_INT >= 28) {
            params.layoutInDisplayCutoutMode =
                    WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
        }
        return params;
    }

    private void add(boolean wantsTouch) {
        touchable = wantsTouch;
        if (activity.getWindow().getDecorView().getWindowToken() == null) {
            return;
        }
        layer = new Layer(activity);
        try {
            activity.getWindowManager().addView(layer, params());
        } catch (RuntimeException e) {
            // The window is going away.
            layer = null;
        }
    }

    private void remove() {
        if (layer != null && !embedded) {
            try {
                activity.getWindowManager().removeViewImmediate(layer);
            } catch (RuntimeException e) {
                // Already gone with the activity's window.
            }
            layer = null;
        }
    }

    /** UI thread: the shape the mouse's pointer takes over what zalor draws. */
    void pointerIcon(int icon) {
        pointerIcon = icon;
        if (layer != null) {
            layer.setPointerIcon(PointerIcon.getSystemIcon(activity, icon));
        }
    }

    /** The layer while it is there; null otherwise. */
    View view() {
        return layer;
    }

    // ---- From Rust ----

    /** Any thread. */
    public void update(int[] ints, String[] strings, int focus) {
        main.post(() -> {
            A11yTree.Diff diff = tree.load(ints, strings, focus);
            // The reader waits for this before it looks for the next row.
            if (scrolled != -1) {
                if (tree.get(scrolled) != null) {
                    send(scrolled, AccessibilityEvent.TYPE_VIEW_SCROLLED);
                }
                scrolled = -1;
            }
            // A late tree for a surface that is gone.
            if (layer == null || layer.getParent() == null) {
                return;
            }
            if (accessibilityFocus != HOST && tree.get(accessibilityFocus) == null) {
                accessibilityFocus = HOST;
                layer.invalidate();
            }
            if (diff.content) {
                changed();
            }
            for (int id : diff.texts) {
                send(id, AccessibilityEvent.TYPE_VIEW_TEXT_CHANGED);
            }
            for (int id : diff.selections) {
                send(id, AccessibilityEvent.TYPE_VIEW_TEXT_SELECTION_CHANGED);
            }
            if (diff.focused != -1) {
                send(diff.focused, AccessibilityEvent.TYPE_VIEW_FOCUSED);
            }
        });
    }

    /** Any thread. */
    @SuppressWarnings("deprecation")
    public void announce(String[] said) {
        main.post(() -> {
            if (layer != null) {
                for (String words : said) {
                    layer.announceForAccessibility(words);
                }
            }
        });
    }

    private void changed() {
        if (!accessibility.isEnabled()) {
            return;
        }
        AccessibilityEvent event =
                new AccessibilityEventCompat(AccessibilityEvent.TYPE_WINDOW_CONTENT_CHANGED).event;
        event.setContentChangeTypes(AccessibilityEvent.CONTENT_CHANGE_TYPE_SUBTREE);
        layer.onInitializeAccessibilityEvent(event);
        layer.sendAccessibilityEventUnchecked(event);
    }

    /** AccessibilityEvent's constructor is new in API 30. */
    private static final class AccessibilityEventCompat {
        final AccessibilityEvent event;

        @SuppressWarnings("deprecation")
        AccessibilityEventCompat(int type) {
            event = AccessibilityEvent.obtain(type);
        }
    }

    private void send(int id, int type) {
        A11yTree.Node node = tree.get(id);
        if (layer == null || layer.getParent() == null || !accessibility.isEnabled()
                || node == null) {
            return;
        }
        AccessibilityEvent event = new AccessibilityEventCompat(type).event;
        event.setPackageName(context.getPackageName());
        event.setClassName(A11yTree.className(node.role));
        event.setSource(layer, id);
        event.setEnabled(!node.is(A11yTree.DISABLED));
        event.setPassword(node.is(A11yTree.PASSWORD));
        event.setChecked(node.is(A11yTree.CHECKED));
        if (node.role == A11yTree.ROLE_EDIT) {
            event.getText().add(node.text);
            event.setFromIndex(Math.max(0, node.selectionStart));
            event.setToIndex(Math.max(0, node.selectionEnd));
            event.setItemCount(node.text.length());
        } else {
            event.setContentDescription(node.name);
        }
        layer.getParent().requestSendAccessibilityEvent(layer, event);
    }

    // ---- The view ----

    private final class Layer extends View {
        private final Provider provider = new Provider();

        Layer(Context context) {
            super(context);
            setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_YES);
            // Only tools that say they are for accessibility read a chat.
            if (Build.VERSION.SDK_INT >= 34) {
                setAccessibilityDataSensitive(ACCESSIBILITY_DATA_SENSITIVE_YES);
            }
            // Files and text dropped from another app arrive at the window on top.
            setOnDragListener((view, event) -> files.drag(event));
            setPointerIcon(PointerIcon.getSystemIcon(context, pointerIcon));
        }

        @Override
        public AccessibilityNodeProvider getAccessibilityNodeProvider() {
            return provider;
        }

        @Override
        protected void onLayout(boolean changed, int l, int t, int r, int b) {
            super.onLayout(changed, l, t, r, b);
            measureOffset();
        }

        private void measureOffset() {
            int[] mine = new int[2];
            int[] theirs = new int[2];
            getLocationOnScreen(mine);
            activity.getWindow().getDecorView().getLocationOnScreen(theirs);
            offsetX = mine[0] - theirs[0];
            offsetY = mine[1] - theirs[1];
        }

        @Override
        public boolean onTouchEvent(MotionEvent event) {
            measureOffset();
            if (event.getActionMasked() == MotionEvent.ACTION_DOWN) {
                clicking = event.getToolType(0) == MotionEvent.TOOL_TYPE_MOUSE
                        || stylusButton(event);
            }
            if (clicking) {
                mouseTouch(event);
            } else {
                touch(event);
            }
            return true;
        }

        @Override
        public boolean onGenericMotionEvent(MotionEvent event) {
            if (event.getActionMasked() == MotionEvent.ACTION_SCROLL) {
                pointer(WHEEL, event, 0, 0, event.getAxisValue(MotionEvent.AXIS_HSCROLL),
                        event.getAxisValue(MotionEvent.AXIS_VSCROLL));
                return true;
            }
            return super.onGenericMotionEvent(event);
        }

        @Override
        public boolean dispatchHoverEvent(MotionEvent event) {
            int tool = event.getToolType(0);
            // A stylus held over the screen hovers as a mouse does.
            if (tool == MotionEvent.TOOL_TYPE_MOUSE || tool == MotionEvent.TOOL_TYPE_STYLUS
                    && !accessibility.isTouchExplorationEnabled()) {
                pointer(event.getActionMasked() == MotionEvent.ACTION_HOVER_EXIT
                        ? MOUSE_GONE : MOUSE_MOVE, event, 0, 0, 0, 0);
                return true;
            }
            if (!accessibility.isTouchExplorationEnabled()) {
                return super.dispatchHoverEvent(event);
            }
            measureOffset();
            return explore(event);
        }
    }

    /** The finger of a screen reader's user over the virtual views. */
    boolean explore(MotionEvent event) {
        int id = event.getActionMasked() == MotionEvent.ACTION_HOVER_EXIT ? HOST
                : tree.hit((int) event.getX() + offsetX, (int) event.getY() + offsetY);
        if (id != hovered) {
            if (id != HOST) {
                send(id, AccessibilityEvent.TYPE_VIEW_HOVER_ENTER);
            }
            if (hovered != HOST) {
                send(hovered, AccessibilityEvent.TYPE_VIEW_HOVER_EXIT);
            }
            hovered = id;
        }
        return true;
    }

    private void pointer(
            int kind, MotionEvent event, int index, int id, float dx, float dy) {
        int meta = event.getMetaState();
        int modifiers = ((meta & KeyEvent.META_CTRL_ON) != 0 ? 1 : 0)
                | ((meta & KeyEvent.META_SHIFT_ON) != 0 ? 2 : 0)
                | ((meta & KeyEvent.META_ALT_ON) != 0 ? 4 : 0);
        nativePointer(kind, event.getX(index) + offsetX, event.getY(index) + offsetY, id, dx, dy,
                modifiers);
    }

    private static boolean stylusButton(MotionEvent event) {
        return event.getToolType(0) == MotionEvent.TOOL_TYPE_STYLUS
                && (event.getButtonState() & MotionEvent.BUTTON_STYLUS_PRIMARY) != 0;
    }

    private void mouseTouch(MotionEvent event) {
        switch (event.getActionMasked()) {
            case MotionEvent.ACTION_DOWN:
                int buttons = event.getButtonState();
                mouseButton = (buttons & (MotionEvent.BUTTON_SECONDARY
                        | MotionEvent.BUTTON_STYLUS_PRIMARY)) != 0 ? 1
                        : (buttons & MotionEvent.BUTTON_TERTIARY) != 0 ? 2 : 0;
                pointer(MOUSE_DOWN, event, 0, mouseButton, 0, 0);
                break;
            case MotionEvent.ACTION_MOVE:
                pointer(MOUSE_MOVE, event, 0, 0, 0, 0);
                break;
            case MotionEvent.ACTION_UP:
            case MotionEvent.ACTION_CANCEL:
                pointer(MOUSE_UP, event, 0, mouseButton, 0, 0);
                break;
            default:
                break;
        }
    }

    private void touch(MotionEvent event) {
        int action = event.getActionMasked();
        int index = event.getActionIndex();
        switch (action) {
            case MotionEvent.ACTION_DOWN:
            case MotionEvent.ACTION_POINTER_DOWN:
                pointer(TOUCH_DOWN, event, index, event.getPointerId(index), 0, 0);
                break;
            case MotionEvent.ACTION_UP:
            case MotionEvent.ACTION_POINTER_UP:
                // Android marks a palm it took for a finger (13 up): no click for it.
                boolean palm = Build.VERSION.SDK_INT >= 33
                        && (event.getFlags() & MotionEvent.FLAG_CANCELED) != 0;
                pointer(palm ? TOUCH_CANCEL : TOUCH_UP,
                        event, index, event.getPointerId(index), 0, 0);
                break;
            case MotionEvent.ACTION_MOVE:
            case MotionEvent.ACTION_CANCEL:
                for (int i = 0; i < event.getPointerCount(); i++) {
                    pointer(action == MotionEvent.ACTION_MOVE ? TOUCH_MOVE : TOUCH_CANCEL,
                            event, i, event.getPointerId(i), 0, 0);
                }
                break;
            default:
                break;
        }
    }

    // ---- What the screen reader reads and asks ----

    private final class Provider extends AccessibilityNodeProvider {
        @Override
        @SuppressWarnings("deprecation")
        public AccessibilityNodeInfo createAccessibilityNodeInfo(int id) {
            if (layer == null) {
                return null;
            }
            if (id == HOST) {
                AccessibilityNodeInfo host = AccessibilityNodeInfo.obtain(layer);
                layer.onInitializeAccessibilityNodeInfo(host);
                for (int child : tree.roots()) {
                    host.addChild(layer, child);
                }
                return host;
            }
            A11yTree.Node node = tree.get(id);
            if (node == null) {
                return null;
            }
            AccessibilityNodeInfo info = AccessibilityNodeInfo.obtain(layer, id);
            info.setPackageName(context.getPackageName());
            info.setClassName(A11yTree.className(node.role));
            if (node.parent == -1) {
                info.setParent(layer);
            } else {
                info.setParent(layer, node.parent);
            }
            for (int child : node.children) {
                info.addChild(layer, child);
            }
            int[] window = new int[2];
            (embedded ? layer : activity.getWindow().getDecorView()).getLocationOnScreen(window);
            Rect bounds = new Rect(node.left, node.top, node.right, node.bottom);
            Rect inParent = new Rect(bounds);
            A11yTree.Node parent = tree.get(node.parent);
            inParent.offset(parent == null ? -offsetX : -parent.left,
                    parent == null ? -offsetY : -parent.top);
            info.setBoundsInParent(inParent);
            bounds.offset(window[0], window[1]);
            info.setBoundsInScreen(bounds);
            fill(info, node);
            info.setVisibleToUser(true);
            info.setFocused(tree.focus() == id);
            info.setAccessibilityFocused(accessibilityFocus == id);
            info.addAction(accessibilityFocus == id
                    ? AccessibilityNodeInfo.AccessibilityAction.ACTION_CLEAR_ACCESSIBILITY_FOCUS
                    : AccessibilityNodeInfo.AccessibilityAction.ACTION_ACCESSIBILITY_FOCUS);
            info.addAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_SHOW_ON_SCREEN);
            return info;
        }

        private void fill(AccessibilityNodeInfo info, A11yTree.Node node) {
            boolean edit = node.role == A11yTree.ROLE_EDIT;
            if (edit) {
                info.setEditable(true);
                info.setText(node.text);
                info.setHintText(node.name.isEmpty() ? node.hint : node.name);
                info.setMultiLine(node.is(A11yTree.MULTILINE));
                if (node.selectionStart >= 0) {
                    info.setTextSelection(Math.min(node.selectionStart, node.selectionEnd),
                            Math.max(node.selectionStart, node.selectionEnd));
                }
                info.addAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_SET_TEXT);
                info.addAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_SET_SELECTION);
                info.addAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_FOCUS);
            } else {
                info.setContentDescription(node.name);
                if (node.role == A11yTree.ROLE_TEXT) {
                    info.setText(node.name);
                }
            }
            if (edit || node.role == A11yTree.ROLE_TEXT) {
                info.addAction(AccessibilityNodeInfo.ACTION_NEXT_AT_MOVEMENT_GRANULARITY);
                info.addAction(AccessibilityNodeInfo.ACTION_PREVIOUS_AT_MOVEMENT_GRANULARITY);
                info.setMovementGranularities(A11yTree.BY_CHARACTER | A11yTree.BY_WORD
                        | A11yTree.BY_LINE | A11yTree.BY_PARAGRAPH);
            }
            info.setEnabled(!node.is(A11yTree.DISABLED));
            info.setPassword(node.is(A11yTree.PASSWORD));
            info.setCheckable(node.is(A11yTree.CHECKABLE));
            info.setChecked(node.is(A11yTree.CHECKED));
            info.setSelected(node.is(A11yTree.SELECTED));
            info.setFocusable(node.is(A11yTree.FOCUSABLE));
            // A list only holds its rows; a reader past the last of them asks it to scroll.
            boolean list = node.role == A11yTree.ROLE_LIST;
            if (list) {
                info.setScrollable(true);
                info.addAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_SCROLL_FORWARD);
                info.addAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_SCROLL_BACKWARD);
            }
            if (Build.VERSION.SDK_INT >= 28) {
                info.setHeading(node.is(A11yTree.HEADING));
                info.setScreenReaderFocusable(!list);
            }
            if (node.is(A11yTree.CLICKABLE)) {
                info.setClickable(true);
                info.setLongClickable(true);
                info.addAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_CLICK);
                info.addAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_LONG_CLICK);
            }
        }

        @Override
        public AccessibilityNodeInfo findFocus(int focus) {
            int id = focus == AccessibilityNodeInfo.FOCUS_ACCESSIBILITY
                    ? accessibilityFocus : tree.focus();
            return tree.get(id) == null ? null : createAccessibilityNodeInfo(id);
        }

        @Override
        public boolean performAction(int id, int action, Bundle arguments) {
            if (layer == null) {
                return false;
            }
            if (id == HOST) {
                return layer.performAccessibilityAction(action, arguments);
            }
            A11yTree.Node node = tree.get(id);
            if (node == null) {
                return false;
            }
            switch (action) {
                case AccessibilityNodeInfo.ACTION_ACCESSIBILITY_FOCUS:
                    accessibilityFocus = id;
                    layer.invalidate();
                    send(id, AccessibilityEvent.TYPE_VIEW_ACCESSIBILITY_FOCUSED);
                    return true;
                case AccessibilityNodeInfo.ACTION_CLEAR_ACCESSIBILITY_FOCUS:
                    if (accessibilityFocus == id) {
                        accessibilityFocus = HOST;
                        layer.invalidate();
                        send(id, AccessibilityEvent.TYPE_VIEW_ACCESSIBILITY_FOCUS_CLEARED);
                    }
                    return true;
                case AccessibilityNodeInfo.ACTION_CLICK:
                    sink.ask(id, ASK_CLICK, "");
                    send(id, AccessibilityEvent.TYPE_VIEW_CLICKED);
                    // A field already focused only needs its keyboard back.
                    if (node.role == A11yTree.ROLE_EDIT && tree.focus() == id) {
                        ime.show();
                    }
                    return true;
                case AccessibilityNodeInfo.ACTION_LONG_CLICK:
                    sink.ask(id, ASK_LONG_CLICK, "");
                    return true;
                case AccessibilityNodeInfo.ACTION_FOCUS:
                    sink.ask(id, ASK_FOCUS, "");
                    return true;
                case AccessibilityNodeInfo.ACTION_SCROLL_FORWARD:
                    scrolled = id;
                    sink.ask(id, ASK_SCROLL_FORWARD, "");
                    return true;
                case AccessibilityNodeInfo.ACTION_SCROLL_BACKWARD:
                    scrolled = id;
                    sink.ask(id, ASK_SCROLL_BACK, "");
                    return true;
                case AccessibilityNodeInfo.ACTION_SET_TEXT:
                    CharSequence words = arguments == null ? null : arguments.getCharSequence(
                            AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE);
                    sink.ask(id, ASK_SET_TEXT, words == null ? "" : words.toString());
                    return true;
                case AccessibilityNodeInfo.ACTION_SET_SELECTION:
                    if (tree.focus() != id || arguments == null) {
                        return false;
                    }
                    return ime.selectFromReader(
                            arguments.getInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT),
                            arguments.getInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT));
                case AccessibilityNodeInfo.ACTION_NEXT_AT_MOVEMENT_GRANULARITY:
                    return step(node, arguments, true);
                case AccessibilityNodeInfo.ACTION_PREVIOUS_AT_MOVEMENT_GRANULARITY:
                    return step(node, arguments, false);
                default:
                    if (action == android.R.id.accessibilityActionShowOnScreen) {
                        sink.ask(id, ASK_SHOW, "");
                        return true;
                    }
                    return false;
            }
        }

        private int cursorId = HOST;
        private int cursor = -1;

        /** Reading by character, word or line; in the focused field the caret follows. */
        private boolean step(A11yTree.Node node, Bundle arguments, boolean forward) {
            if (arguments == null || node.is(A11yTree.PASSWORD)) {
                return false;
            }
            int granularity = arguments.getInt(
                    AccessibilityNodeInfo.ACTION_ARGUMENT_MOVEMENT_GRANULARITY_INT);
            String text = node.role == A11yTree.ROLE_EDIT ? node.text : node.name;
            boolean field = node.role == A11yTree.ROLE_EDIT && tree.focus() == node.id;
            if (cursorId != node.id) {
                cursorId = node.id;
                cursor = field ? node.selectionEnd : -1;
            }
            int[] piece = A11yTree.move(text, cursor, granularity, forward);
            if (piece == null) {
                return false;
            }
            cursor = forward ? piece[1] : piece[0];
            if (field) {
                ime.selectFromReader(cursor, cursor);
            }
            AccessibilityEvent event = new AccessibilityEventCompat(
                    AccessibilityEvent.TYPE_VIEW_TEXT_TRAVERSED_AT_MOVEMENT_GRANULARITY).event;
            event.setPackageName(context.getPackageName());
            event.setClassName(A11yTree.className(node.role));
            event.setSource(layer, node.id);
            event.getText().add(text);
            event.setFromIndex(piece[0]);
            event.setToIndex(piece[1]);
            event.setMovementGranularity(granularity);
            event.setAction(forward
                    ? AccessibilityNodeInfo.ACTION_NEXT_AT_MOVEMENT_GRANULARITY
                    : AccessibilityNodeInfo.ACTION_PREVIOUS_AT_MOVEMENT_GRANULARITY);
            layer.getParent().requestSendAccessibilityEvent(layer, event);
            return true;
        }
    }
}
