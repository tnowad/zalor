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
 * every Back is taken, the one that leaves too: left to itself the system finishes an activity
 * that a share, a link or a notification started, and the process ends with it. Leaving is
 * Rust's to decide (to the background while messages are delivered or a call is on).
 */
final class SystemUi {
    private static native void nativeInsets(int left, int top, int right, int bottom);

    private static native void nativeBack();

    static native void nativeTrimMemory();

    private final Activity activity;
    SystemUi(Activity activity) {
        this.activity = activity;
    }

    void attach() {
        if (Build.VERSION.SDK_INT >= 30) {
            edgeToEdge();
        }
        if (Build.VERSION.SDK_INT >= 33) {
            takeBack();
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
    void update(boolean dark) {
        if (Build.VERSION.SDK_INT >= 30) {
            WindowInsetsController bars = activity.getWindow().getInsetsController();
            if (bars != null) {
                int light = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS
                        | WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS;
                bars.setSystemBarsAppearance(dark ? 0 : light, light);
            }
        }
    }

    /** Unregistered with the activity, by the system. */
    @TargetApi(33)
    private void takeBack() {
        activity.getOnBackInvokedDispatcher().registerOnBackInvokedCallback(
                OnBackInvokedDispatcher.PRIORITY_DEFAULT, SystemUi::nativeBack);
    }
}
