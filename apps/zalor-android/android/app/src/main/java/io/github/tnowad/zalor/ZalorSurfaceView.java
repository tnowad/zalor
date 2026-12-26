package io.github.tnowad.zalor;

import android.app.Activity;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.res.Configuration;
import android.media.AudioAttributes;
import android.media.AudioFocusRequest;
import android.media.AudioManager;
import android.os.Build;
import android.util.DisplayMetrics;
import android.util.Log;
import android.view.MotionEvent;
import android.view.Surface;
import android.view.SurfaceHolder;
import android.view.SurfaceView;
import android.view.ViewGroup;
import android.view.accessibility.AccessibilityManager;
import android.view.accessibility.AccessibilityNodeProvider;
import android.widget.FrameLayout;

/**
 * One chat, drawn by Rust (crates/zalor-ui/src/host) into a surface of its own, with its own
 * keyboard editor (ImeView) and screen reader tree (InputLayer). It needs no activity, so an
 * overlay window can hold it as well. The owner calls {@link #front} and {@link #release}.
 */
final class ZalorSurfaceView extends FrameLayout {
    private static final String TAG = "zalor-surface";

    /** UI thread. */
    interface Listener {
        /** The chat is on the screen. */
        void shown();

        /** It must go: app lock, hidden chat, another account. */
        void closed();

        /** It cannot be drawn: show something else. */
        void failed();

        /** The app's own window was opened for something asked here. */
        default void openedApp() {
        }

        /** Whether {@link ZalorSurfaceView#back} now has something to close. */
        default void backChanged(boolean can) {
        }

        /** What a window of this chat is to be called; empty for the app's own name. */
        default void titled(String name) {
        }
    }

    private static native long nativeOpen(
            ZalorSurfaceView view, String conv, String account, boolean window);

    private static native boolean nativeSimpleBubble();

    private static native void nativeAttach(
            long handle, Surface surface, int width, int height, float density,
            int screenWidth, int screenHeight);

    private static native void nativeResize(long handle, int width, int height, float density,
            int screenWidth, int screenHeight);

    private static native void nativeDetach(long handle);

    private static native void nativeClose(long handle);

    private static native void nativeTrim();

    private static native void nativeTouch(long handle, int action, int finger, float x, float y);

    private static native void nativeBack(long handle);

    private static native void nativeMicElsewhere(long handle);

    private static native void nativeSilence(long handle);

    private static native void nativeFocus(long handle, boolean focused);

    private static native void nativeImeState(
            long handle, int epoch, String text, int start, int end);

    private static native void nativeImeKey(long handle, int epoch, int key);

    private static native void nativeReader(long handle, boolean on);

    private static native void nativeAsk(long handle, int id, int ask, String text);

    private final Listener listener;
    private boolean canBack;
    /** Held while a voice message or video plays here. */
    private AudioFocusRequest focus;
    /** Headphones pulled out: the speaker does not take over. Listened for with the focus. */
    private final BroadcastReceiver noisy = new BroadcastReceiver() {
        @Override
        public void onReceive(Context context, Intent intent) {
            if (handle != 0) {
                nativeSilence(handle);
            }
        }
    };
    private final Screen screen;
    private final ImeView ime;
    private final InputLayer reader;
    private volatile long handle;
    private boolean attached;

    /** Whether the user chose the plain view for bubbles (Settings, Notifications). */
    static boolean simpleBubbleChosen() {
        System.loadLibrary("zalor_android");
        return nativeSimpleBubble();
    }

    /** Has the app open this chat once it shows, if it is still of this account. */
    static void openInApp(String account, String conv) {
        System.loadLibrary("zalor_android");
        nativeOpenInApp(account, conv);
    }

    private static native void nativeOpenInApp(String account, String conv);

    /** Whether this account's chat is hidden, locked or not the one signed in, where known. */
    static boolean refused(String account, String conv) {
        System.loadLibrary("zalor_android");
        return nativeRefused(account, conv);
    }

    private static native boolean nativeRefused(String account, String conv);

    private static native void nativeFontScale(float fontScale);

    /** The main window may be gone, which otherwise says what the system's font size is. */
    @Override
    protected void onConfigurationChanged(Configuration configuration) {
        super.onConfigurationChanged(configuration);
        nativeFontScale(configuration.fontScale);
    }

    ZalorSurfaceView(Context context, String conv, Listener listener) {
        this(context, null, conv, listener);
    }

    /** {@code account}: whose chat it is, refused if another is signed in; null: the one now. */
    ZalorSurfaceView(Context context, String account, String conv, Listener listener) {
        this(context, account, conv, false, listener);
    }

    /** `window`: a chat window of the app rather than a bubble or a head over other apps. */
    ZalorSurfaceView(
            Context context, String account, String conv, boolean window, Listener listener) {
        super(context);
        this.listener = listener;
        System.loadLibrary("zalor_android");
        // No FileActions: pictures pasted from the keyboard go to the main window only.
        ime = new ImeView(context, null);
        ime.sink = new ImeView.Sink() {
            @Override
            public void state(int epoch, String text, int start, int end) {
                if (handle != 0) {
                    nativeImeState(handle, epoch, text, start, end);
                }
            }

            @Override
            public void key(int epoch, int key) {
                if (handle != 0) {
                    nativeImeKey(handle, epoch, key);
                }
            }
        };
        screen = new Screen(context);
        reader = InputLayer.embedded(context, ime, new InputLayer.Sink() {
            @Override
            public void reader(boolean on) {
                if (handle != 0) {
                    nativeReader(handle, on);
                }
            }

            @Override
            public void ask(int id, int ask, String text) {
                if (handle != 0) {
                    nativeAsk(handle, id, ask, text);
                }
            }
        }, screen);
        screen.provider = reader.provider();
        addView(ime, new ViewGroup.LayoutParams(1, 1));
        addView(screen, new ViewGroup.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));
        handle = nativeOpen(this, conv, account, window);
        if (handle != 0 && !(context instanceof Activity)) {
            nativeMicElsewhere(handle);
        }
        Log.i(TAG, handle != 0 ? "opened" : "not offered");
    }

    /** False: there is nothing to draw it; show something else. */
    boolean opened() {
        return handle != 0;
    }

    /** Whether the user is looking at it and typing goes to it: only then is the chat read. */
    void front(boolean focused) {
        if (handle != 0) {
            nativeFocus(handle, focused);
        }
    }

    /** As VoiceControls does for the app's own window: others pause while this plays. */
    public void sounding(boolean on) {
        post(() -> {
            if (on) {
                takeSound();
            } else {
                leaveSound();
            }
        });
    }

    private void takeSound() {
        // Posted by a frame: the view may have left the screen since.
        if (focus != null || !attached) {
            return;
        }
        focus = new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT)
                .setAudioAttributes(new AudioAttributes.Builder()
                        .setUsage(AudioAttributes.USAGE_MEDIA)
                        .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                        .build())
                .setOnAudioFocusChangeListener(change -> {
                    if (change < 0 && handle != 0) {
                        nativeSilence(handle);
                    }
                })
                .build();
        IntentFilter unplugged = new IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY);
        if (Build.VERSION.SDK_INT >= 33) {
            getContext().registerReceiver(noisy, unplugged, Context.RECEIVER_NOT_EXPORTED);
        } else {
            getContext().registerReceiver(noisy, unplugged);
        }
        AudioManager audio = getContext().getSystemService(AudioManager.class);
        if (audio.requestAudioFocus(focus) != AudioManager.AUDIOFOCUS_REQUEST_GRANTED
                && handle != 0) {
            // A call has the sound.
            nativeSilence(handle);
        }
    }

    private void leaveSound() {
        if (focus == null) {
            return;
        }
        getContext().unregisterReceiver(noisy);
        getContext().getSystemService(AudioManager.class).abandonAudioFocusRequest(focus);
        focus = null;
    }

    /** Back: closes what is open inside the chat. False when nothing is. */
    boolean back() {
        if (handle == 0 || !canBack) {
            return false;
        }
        nativeBack(handle);
        return true;
    }

    public void titled(String name) {
        post(() -> listener.titled(name));
    }

    public void backable(boolean can) {
        post(() -> {
            canBack = can;
            listener.backChanged(can);
        });
    }

    /** The system is short of memory. */
    void trim() {
        nativeTrim();
    }

    void release() {
        if (handle == 0) {
            return;
        }
        detach();
        nativeClose(handle);
        handle = 0;
    }

    private void detach() {
        leaveSound();
        if (attached) {
            attached = false;
            reader.stop();
            ime.stop();
            nativeDetach(handle);
        }
    }

    private final class Screen extends SurfaceView implements SurfaceHolder.Callback {
        AccessibilityNodeProvider provider;

        Screen(Context context) {
            super(context);
            setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_YES);
            // Only tools that say they are for accessibility read a chat.
            if (Build.VERSION.SDK_INT >= 34) {
                setAccessibilityDataSensitive(ACCESSIBILITY_DATA_SENSITIVE_YES);
            }
            getHolder().addCallback(this);
        }

        @Override
        public void surfaceCreated(SurfaceHolder holder) {
        }

        @Override
        // getRealMetrics: what replaces it starts at API 30.
        @SuppressWarnings("deprecation")
        public void surfaceChanged(SurfaceHolder holder, int format, int width, int height) {
            if (handle == 0) {
                return;
            }
            float density = getResources().getDisplayMetrics().density;
            // The screen this view is on, whatever size the app's own window has.
            DisplayMetrics screen = new DisplayMetrics();
            if (getDisplay() != null) {
                getDisplay().getRealMetrics(screen);
            }
            if (attached) {
                nativeResize(handle, width, height, density,
                        screen.widthPixels, screen.heightPixels);
                return;
            }
            attached = true;
            nativeFontScale(getResources().getConfiguration().fontScale);
            nativeAttach(handle, holder.getSurface(), width, height, density,
                    screen.widthPixels, screen.heightPixels);
            reader.start();
        }

        @Override
        public void surfaceDestroyed(SurfaceHolder holder) {
            detach();
        }

        @Override
        public boolean onTouchEvent(MotionEvent event) {
            if (handle == 0) {
                return false;
            }
            int action = event.getActionMasked();
            int index = event.getActionIndex();
            switch (action) {
                case MotionEvent.ACTION_DOWN:
                case MotionEvent.ACTION_POINTER_DOWN:
                    touch(0, event, index);
                    break;
                case MotionEvent.ACTION_UP:
                case MotionEvent.ACTION_POINTER_UP:
                    touch(2, event, index);
                    break;
                case MotionEvent.ACTION_MOVE:
                case MotionEvent.ACTION_CANCEL:
                    for (int i = 0; i < event.getPointerCount(); i++) {
                        touch(action == MotionEvent.ACTION_MOVE ? 1 : 3, event, i);
                    }
                    break;
                default:
                    break;
            }
            return true;
        }

        private void touch(int action, MotionEvent event, int index) {
            nativeTouch(handle, action, event.getPointerId(index), event.getX(index),
                    event.getY(index));
        }

        @Override
        public boolean dispatchHoverEvent(MotionEvent event) {
            AccessibilityManager manager =
                    getContext().getSystemService(AccessibilityManager.class);
            if (!manager.isTouchExplorationEnabled()) {
                return super.dispatchHoverEvent(event);
            }
            return reader.explore(event);
        }

        @Override
        public AccessibilityNodeProvider getAccessibilityNodeProvider() {
            return provider;
        }
    }

    // ---- From the render thread ----

    public void keyboardStart(
            int epoch, String text, int start, int end, boolean password, int kind) {
        post(() -> ime.start(epoch, text, start, end, password, kind));
    }

    public void keyboardSelect(int epoch, int start, int end) {
        post(() -> ime.select(epoch, start, end));
    }

    public void keyboardShow() {
        post(ime::show);
    }

    public void keyboardStop() {
        post(ime::stop);
    }

    public void readerTree(int[] numbers, String[] words, int focus) {
        reader.update(numbers, words, focus);
    }

    public void announce(String[] words) {
        reader.announce(words);
    }

    public void shown() {
        post(listener::shown);
    }

    public void closed() {
        post(listener::closed);
    }

    public void failed() {
        post(listener::failed);
    }

    public void openApp() {
        post(() -> {
            getContext().startActivity(new Intent(getContext(), ZalorActivity.class)
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
            listener.openedApp();
        });
    }
}
