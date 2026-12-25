package io.github.tnowad.zalor;

import android.annotation.TargetApi;
import android.app.Activity;
import android.graphics.Color;
import android.graphics.Insets;
import android.os.Build;
import android.view.View;
import android.view.Window;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.WindowManager;
import android.window.OnBackInvokedCallback;
import android.window.OnBackInvokedDispatcher;

/**
 * The window's edges and Back (crates/zalor-ui/src/platform/android_window.rs).
 *
 * From Android 11 the window is drawn edge to edge and Rust is told what the bars, the cut-outs
 * and the keyboard cover; before, the system keeps the window clear of them. From Android 13
 * Back is taken only while there is something to close, so that otherwise the system shows where
 * it goes (predictive back) and leaves the app by itself.
 */
final class SystemUi {
    private static native void nativeInsets(int left, int top, int right, int bottom);

    private static native void nativeBack();

    static native void nativeTrimMemory();

    private final Activity activity;
    /** An OnBackInvokedCallback while registered; Object so that the class loads before 33. */
    private Object back;

    SystemUi(Activity activity) {
        this.activity = activity;
    }

    void attach() {
        if (Build.VERSION.SDK_INT >= 30) {
            edgeToEdge();
        }
    }

    @TargetApi(30)
    @SuppressWarnings("deprecation")
    private void edgeToEdge() {
        Window window = activity.getWindow();
        window.setDecorFitsSystemWindows(false);
        window.setStatusBarColor(Color.TRANSPARENT);
        window.setNavigationBarColor(Color.TRANSPARENT);
        WindowManager.LayoutParams params = window.getAttributes();
        params.layoutInDisplayCutoutMode =
                WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS;
        window.setAttributes(params);
        window.getDecorView().setOnApplyWindowInsetsListener((View view, WindowInsets insets) -> {
            Insets covered = insets.getInsets(WindowInsets.Type.systemBars()
                    | WindowInsets.Type.displayCutout()
                    | WindowInsets.Type.ime());
            nativeInsets(covered.left, covered.top, covered.right, covered.bottom);
            return view.onApplyWindowInsets(insets);
        });
    }

    /** UI thread. */
    void update(boolean wantsBack, boolean dark) {
        if (Build.VERSION.SDK_INT >= 30) {
            WindowInsetsController bars = activity.getWindow().getInsetsController();
            if (bars != null) {
                int light = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS
                        | WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS;
                bars.setSystemBarsAppearance(dark ? 0 : light, light);
            }
        }
        if (Build.VERSION.SDK_INT >= 33) {
            back(wantsBack);
        }
    }

    @TargetApi(33)
    private void back(boolean wanted) {
        OnBackInvokedDispatcher dispatcher = activity.getOnBackInvokedDispatcher();
        if (wanted && back == null) {
            OnBackInvokedCallback callback = SystemUi::nativeBack;
            dispatcher.registerOnBackInvokedCallback(
                    OnBackInvokedDispatcher.PRIORITY_DEFAULT, callback);
            back = callback;
        } else if (!wanted && back != null) {
            dispatcher.unregisterOnBackInvokedCallback((OnBackInvokedCallback) back);
            back = null;
        }
    }
}
