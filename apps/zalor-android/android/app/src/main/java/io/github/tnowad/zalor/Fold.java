package io.github.tnowad.zalor;

import android.app.Activity;
import android.graphics.Rect;
import java.lang.reflect.Method;
import java.util.List;
import java.util.function.Consumer;

/**
 * Where a hinge or fold runs through the window: from top to bottom, so that the two panes meet
 * there, or across it with the phone half open on a table, so that a call's picture stays above
 * it. The phone's own library tells (androidx.window.extensions, where its maker ships it);
 * it is reached by reflection, so zalor carries nothing for it and does without it elsewhere.
 */
final class Fold {
    private static native void nativeFold(int left, int top, int bottom);

    // FoldingFeature's constants.
    private static final int TYPE_HINGE = 2;
    private static final int STATE_HALF_OPENED = 2;

    private Object component;
    private Consumer<Object> listener;

    /** UI thread. */
    void watch(Activity activity) {
        try {
            Object extensions = activity.getClassLoader()
                    .loadClass("androidx.window.extensions.WindowExtensionsProvider")
                    .getMethod("getWindowExtensions")
                    .invoke(null);
            Object found = extensions.getClass()
                    .getMethod("getWindowLayoutComponent")
                    .invoke(extensions);
            if (found == null) {
                return;
            }
            listener = Fold::report;
            method(found, "addWindowLayoutInfoListener", Activity.class, Consumer.class)
                    .invoke(found, activity, listener);
            component = found;
        } catch (ReflectiveOperationException | RuntimeException | LinkageError e) {
            // No such library on this phone, or not one of this shape.
        }
    }

    void stop() {
        if (component == null) {
            return;
        }
        try {
            method(component, "removeWindowLayoutInfoListener", Consumer.class)
                    .invoke(component, listener);
        } catch (ReflectiveOperationException | RuntimeException e) {
            // Goes with the activity either way.
        }
        component = null;
    }

    private static Method method(Object of, String name, Class<?>... takes)
            throws NoSuchMethodException {
        return of.getClass().getMethod(name, takes);
    }

    private static void report(Object info) {
        int left = -1;
        int top = -1;
        int bottom = -1;
        try {
            Object features = method(info, "getDisplayFeatures").invoke(info);
            for (Object feature : (List<?>) features) {
                Rect at = (Rect) method(feature, "getBounds").invoke(feature);
                if (at.height() > at.width()) {
                    left = at.left;
                } else if (splits(feature)) {
                    top = at.top;
                    bottom = at.bottom;
                }
            }
        } catch (ReflectiveOperationException | RuntimeException e) {
            return;
        }
        nativeFold(left, top, bottom);
    }

    /** Held half open, or a hinge with a gap: flat and seamless, it is one screen. */
    private static boolean splits(Object feature) throws ReflectiveOperationException {
        return (int) method(feature, "getState").invoke(feature) == STATE_HALF_OPENED
                || (int) method(feature, "getType").invoke(feature) == TYPE_HINGE;
    }
}
