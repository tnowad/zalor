package io.github.tnowad.zalor;

import android.app.NativeActivity;
import android.content.Intent;
import android.os.Bundle;
import android.view.ViewGroup;

/**
 * NativeActivity plus the view the soft keyboard types into (ImeView). The ime* methods are
 * called from the Rust thread (crates/zalor-ui/src/android_ime.rs) and run on the UI thread.
 */
public class ZalorActivity extends NativeActivity {
    // NativeActivity loads the library with dlopen, which does not resolve Java's native
    // methods; loading it here as well does.
    static {
        System.loadLibrary("zalor_android");
    }

    private ImeView ime;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        ime = new ImeView(this);
        // NativeActivity draws into the window's surface, so this view is never seen.
        addContentView(ime, new ViewGroup.LayoutParams(1, 1));
        Notify.attach(this);
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        Notify.open(intent);
    }

    public void imeStart(
            int epoch, String text, int start, int end, boolean password, int kind) {
        runOnUiThread(() -> ime.start(epoch, text, start, end, password, kind));
    }

    public void imeSelect(int epoch, int start, int end) {
        runOnUiThread(() -> ime.select(epoch, start, end));
    }

    public void imeShow() {
        runOnUiThread(() -> ime.show());
    }

    public void imeStop() {
        runOnUiThread(() -> ime.stop());
    }
}
