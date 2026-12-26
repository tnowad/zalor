package io.github.tnowad.zalor;

import android.app.Activity;
import android.content.Context;
import android.os.Build;
import android.view.MotionEvent;
import android.view.SurfaceHolder;
import android.view.SurfaceView;
import android.view.accessibility.AccessibilityManager;
import android.view.accessibility.AccessibilityNodeProvider;

/**
 * SPIKE: a surface a Rust thread draws the conversation into (crates/zalor-ui/src/host), with
 * its own keyboard editor (ImeView) and screen reader tree (InputLayer, embedded).
 */
final class SpikeHostView extends SurfaceView implements SurfaceHolder.Callback {
    private static native int nativeCreate(SpikeHostView view, android.view.Surface surface,
            int width, int height, float density, float refresh);

    private static native void nativeDestroy(int handle);

    private static native void nativeResize(int handle, int width, int height);

    private static native void nativeTouch(int handle, int kind, int id, float x, float y);

    private static native void nativeImeState(
            int handle, int epoch, String text, int start, int end);

    private static native void nativeImeKey(int handle, int epoch, int key);

    private static native void nativeReader(int handle, boolean on);

    private static native void nativeAsk(int handle, int id, int ask, String text);

    static native void nativeNextChat(int handle);

    static native long nativeFrames(int handle);

    static native String nativeStats(boolean reset);

    private final ImeView ime;
    private final InputLayer a11y;
    private final AccessibilityNodeProvider provider;
    private int handle;

    SpikeHostView(Activity activity, ImeView ime) {
        super(activity);
        this.ime = ime;
        ime.sink = new ImeView.Sink() {
            @Override
            public void state(int epoch, String text, int start, int end) {
                nativeImeState(handle, epoch, text, start, end);
            }

            @Override
            public void key(int epoch, int key) {
                nativeImeKey(handle, epoch, key);
            }
        };
        a11y = InputLayer.embedded(activity, ime, new InputLayer.Sink() {
            @Override
            public void reader(boolean on) {
                nativeReader(handle, on);
            }

            @Override
            public void ask(int id, int ask, String text) {
                nativeAsk(handle, id, ask, text);
            }
        }, this);
        provider = a11y.provider();
        setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_YES);
        if (Build.VERSION.SDK_INT >= 34) {
            setAccessibilityDataSensitive(ACCESSIBILITY_DATA_SENSITIVE_YES);
        }
        getHolder().addCallback(this);
    }

    int handle() {
        return handle;
    }

    @Override
    public void surfaceCreated(SurfaceHolder holder) {
    }

    @Override
    public void surfaceChanged(SurfaceHolder holder, int format, int width, int height) {
        if (handle != 0) {
            nativeResize(handle, width, height);
            return;
        }
        handle = nativeCreate(this, holder.getSurface(), width, height,
                getResources().getDisplayMetrics().density,
                ((Context) getContext()).getSystemService(android.view.WindowManager.class)
                        .getDefaultDisplay().getRefreshRate());
        if (handle != 0) {
            a11y.start();
        }
    }

    @Override
    public void surfaceDestroyed(SurfaceHolder holder) {
        if (handle != 0) {
            a11y.stop();
            ime.stop();
            nativeDestroy(handle);
            handle = 0;
        }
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

    private void touch(int kind, MotionEvent event, int index) {
        nativeTouch(handle, kind, event.getPointerId(index), event.getX(index),
                event.getY(index));
    }

    @Override
    public boolean dispatchHoverEvent(MotionEvent event) {
        AccessibilityManager reader = getContext().getSystemService(AccessibilityManager.class);
        if (!reader.isTouchExplorationEnabled()) {
            return super.dispatchHoverEvent(event);
        }
        return a11y.explore(event);
    }

    @Override
    public AccessibilityNodeProvider getAccessibilityNodeProvider() {
        return provider;
    }

    // ---- From the render thread ----

    public void imeStart(
            int epoch, String text, int start, int end, boolean password, int kind) {
        post(() -> ime.start(epoch, text, start, end, password, kind));
    }

    public void imeSelect(int epoch, int start, int end) {
        post(() -> ime.select(epoch, start, end));
    }

    public void imeShow() {
        post(ime::show);
    }

    public void imeStop() {
        post(ime::stop);
    }

    public void a11yUpdate(int[] ints, String[] strings, int focus) {
        a11y.update(ints, strings, focus);
    }
}
