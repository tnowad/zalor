package io.github.tnowad.zalor;

import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.net.ConnectivityManager;
import android.os.Handler;
import android.os.Looper;
import android.os.PowerManager;
import android.util.Log;

import java.util.function.Consumer;

/**
 * What stands in for {@link FileActions} while the panel of a chat head is in front
 * (platform.rs): there is no activity, and the window may be gone. What starts another screen or
 * writes a file goes through {@link HeadTrampolineActivity}; the rest is answered here. A head
 * offers no reading aloud, no dragging out and no translating.
 *
 * <p>The public methods have the names and signatures platform.rs calls on FileActions.
 */
public final class HeadFiles {
    private static final String TAG = "zalor-heads";
    private static final int MAX_TEXT_CHARS = 20000;
    // speech_ui's states, as platform.rs reads them.
    private static final int NO_SPEECH = 0;

    private final Context context;
    private final Handler main = new Handler(Looper.getMainLooper());

    /** The chat of the head, which its results are for. */
    private final String conv;

    HeadFiles(Context context, String conv) {
        this.context = context;
        this.conv = conv;
    }

    private void act(Consumer<FileActions> what) {
        main.post(() -> HeadTrampolineActivity.run(context, conv, what));
    }

    public void pick(int request, int kind) {
        act(files -> files.pick(request, kind));
    }

    public void export(String path, int to) {
        act(files -> files.export(path, to));
    }

    public void openFile(String path) {
        act(files -> files.openFile(path));
    }

    public void shareFile(String path) {
        act(files -> files.shareFile(path));
    }

    public void share(String text, String[] paths) {
        act(files -> files.share(text, paths));
    }

    public void openUrl(String url) {
        act(files -> files.openUrl(url));
    }

    public void calendar(String title, long begin, String repeat) {
        act(files -> files.calendar(title, begin, repeat));
    }

    public void copyImage(byte[] png) {
        act(files -> files.copyImage(png));
    }

    public void discard(String path) {
        FileActions.discard(context, path);
    }

    public void forgetOut() {
        new Thread(() -> FileActions.forgetOut(context), "zalor-forget").start();
    }

    /** The window has the focus, which is what the clipboard asks for. */
    public void copyText(String text) {
        main.post(() -> {
            try {
                context.getSystemService(ClipboardManager.class).setPrimaryClip(
                        FileActions.sensitive(ClipData.newPlainText("zalor", text)));
            } catch (RuntimeException e) {
                Log.w(TAG, "nothing was copied");
            }
        });
    }

    /** Text only: a copied picture is pasted in the app or from the keyboard. */
    public String clipboardText() {
        ClipData clip = context.getSystemService(ClipboardManager.class).getPrimaryClip();
        if (clip == null || clip.getItemCount() == 0) {
            return null;
        }
        CharSequence text = clip.getItemAt(0).getText();
        if (text == null) {
            return null;
        }
        return text.subSequence(0, Math.min(text.length(), MAX_TEXT_CHARS)).toString();
    }

    public boolean savesResources() {
        PowerManager power = context.getSystemService(PowerManager.class);
        ConnectivityManager network = context.getSystemService(ConnectivityManager.class);
        return (power != null && power.isPowerSaveMode())
                || (network != null && network.isActiveNetworkMetered());
    }

    public int powerState() {
        return 0;
    }

    public int speechState() {
        return NO_SPEECH;
    }

    public void speak(String text) {}

    /** The question this guards is only drawn in the main window. */
    public boolean hideOverlays(boolean on) {
        return false;
    }

    public int textActions() {
        return 0;
    }

    public void textAction(int action, String text) {}

    public void dragFiles(String[] paths) {}

    public void dragText(String text) {}
}
