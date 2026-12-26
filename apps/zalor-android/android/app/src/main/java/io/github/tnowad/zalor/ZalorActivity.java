package io.github.tnowad.zalor;

import android.view.View;
import android.app.NativeActivity;
import android.content.Intent;
import android.content.res.Configuration;
import android.os.Bundle;
import android.view.KeyboardShortcutGroup;
import android.view.Menu;
import android.view.ViewGroup;
import android.view.WindowManager;
import java.util.List;

/**
 * NativeActivity plus the view the soft keyboard types into (ImeView). The ime* methods are
 * called from the Rust thread (crates/zalor-ui/src/platform/android_ime.rs) and run on the UI thread.
 */
public class ZalorActivity extends NativeActivity {
    private static final String PLACE = "zalor.place";
    // NativeActivity loads the library with dlopen, which does not resolve Java's native
    // methods; loading it here as well does.
    static {
        System.loadLibrary("zalor_android");
    }

    private ImeView ime;
    private FileActions files;
    private BackupFolder backups;
    private Guard guard;
    private InputLayer layer;
    private SystemUi systemUi;
    private final Fold fold = new Fold();
    /** Made with the activity: the Rust thread may ask for it before the first frame. */
    private VoiceControls voiceControls;
    private VideoFloat video;
    /** Made with the activity: the Rust thread asks for it while onCreate still runs. */
    private final Vault vault = new Vault();

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        // NativeActivity.onCreate sets the window's soft input mode with no state, replacing the
        // manifest's, and the focused ImeView then brings the keyboard up at launch.
        getWindow().setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_STATE_HIDDEN
                | WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE);
        report(getResources().getConfiguration());
        voiceControls = new VoiceControls(this);
        video = new VideoFloat(this);
        fold.watch(this);
        files = new FileActions(this);
        backups = new BackupFolder(this);
        // Before the first frame: the recent apps must not see a locked app's window.
        guard = new Guard(this);
        if (savedInstanceState != null) {
            String place = savedInstanceState.getString(PLACE);
            if (place != null && !place.isEmpty()) {
                SystemUi.nativeRestore(place);
            }
        }
        // An intent replayed from the recent apps was carried out when it first came: sharing
        // it again would send the same files twice.
        if (savedInstanceState == null
                && (getIntent().getFlags() & Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY) == 0) {
            files.receive(getIntent());
            link(getIntent());
        }
        getWindow().getDecorView().setOnDragListener((view, event) -> files.drag(event));
        ime = new ImeView(this, files);
        // NativeActivity draws into the window's surface, so this view is never seen.
        addContentView(ime, new ViewGroup.LayoutParams(1, 1));
        // Focused, it hears a hardware keyboard's modifiers (ImeView.onKeyPreIme).
        ime.requestFocus();
        layer = new InputLayer(this, ime, files);
        layer.start();
        systemUi = new SystemUi(this);
        systemUi.attach();
        MediaBridge.attach(this);
        Pip.attach(this);
        Notify.attach(this, savedInstanceState == null);
        // After attach: "Call back" of a missed call started the app.
        if (savedInstanceState == null) {
            CallNotify.opened(getIntent());
        }
    }

    @Override
    protected void onSaveInstanceState(Bundle state) {
        super.onSaveInstanceState(state);
        state.putString(PLACE, SystemUi.nativeResume());
    }

    @Override
    public void onLowMemory() {
        super.onLowMemory();
        SystemUi.nativeTrimMemory();
    }

    @Override
    protected void onStart() {
        super.onStart();
        layer.show();
        voiceControls.visible(true);
        StoppedNotice.shown(this, true);
    }

    @Override
    protected void onStop() {
        layer.hide();
        voiceControls.visible(false);
        video.stopped();
        StoppedNotice.shown(this, false);
        super.onStop();
    }

    @Override
    protected void onDestroy() {
        layer.stop();
        fold.stop();
        // What outlives this activity lets go of it.
        backups.detach();
        Permissions.detach(this);
        MediaBridge.detach(this);
        video.release();
        // Before super: it waits there for the Rust side to close the window, which has to
        // know by then that only the window goes.
        nativeDestroying(isFinishing());
        super.onDestroy();
    }

    /** apps/zalor-android/src/runtime.rs. */
    private static native void nativeDestroying(boolean finishing);

    /** Called from the Rust thread (crates/zalor-ui/src/platform/android_window.rs). */
    public void windowState(boolean dark) {
        runOnUiThread(() -> {
            if (systemUi != null) {
                systemUi.update(dark);
            }
        });
    }

    /** Called from the Rust thread (crates/zalor-ui/src/platform/android_a11y.rs). */
    public void a11yUpdate(int[] ints, String[] strings, int focus) {
        InputLayer at = layer;
        if (at != null) {
            at.update(ints, strings, focus);
        }
    }

    /** Called from the Rust thread. */
    public void a11yAnnounce(String[] said) {
        InputLayer at = layer;
        if (at != null) {
            at.announce(said);
        }
    }

    /** Android is short of memory, or zalor is out of sight: the pictures go back. */
    @Override
    @SuppressWarnings("deprecation")
    public void onTrimMemory(int level) {
        super.onTrimMemory(level);
        if (level >= TRIM_MEMORY_RUNNING_LOW) {
            SystemUi.nativeTrimMemory();
        }
    }

    /** The manifest keeps the activity for these changes; the Rust side follows them. */
    @Override
    public void onConfigurationChanged(Configuration configuration) {
        super.onConfigurationChanged(configuration);
        report(configuration);
    }

    private static void report(Configuration c) {
        nativeConfiguration(
                c.fontScale,
                (c.uiMode & Configuration.UI_MODE_NIGHT_MASK) == Configuration.UI_MODE_NIGHT_YES,
                c.getLocales().toLanguageTags(),
                c.screenWidthDp,
                c.screenHeightDp);
    }

    /** A tapped Zalo link or app shortcut; Rust reads it (zalor_model::links). */
    private static void link(Intent intent) {
        if (intent == null || !Intent.ACTION_VIEW.equals(intent.getAction())
                || (intent.getFlags() & Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY) != 0) {
            return;
        }
        String link = intent.getDataString();
        if (link != null && link.length() < 2048) {
            nativeLink(link);
        }
    }

    private static native void nativeLink(String link);

    /** apps/zalor-android/src/platform.rs. */
    private static native void nativeConfiguration(
            float fontScale, boolean dark, String languages, int widthDp, int heightDp);

    /** Called from the Rust thread (crates/zalor-ui/src/platform/android_window.rs). */
    public void pointerIcon(int icon) {
        runOnUiThread(() -> {
            if (layer != null) {
                layer.pointerIcon(icon);
            }
        });
    }

    /** Meta+/ with a hardware keyboard. */
    @Override
    public void onProvideKeyboardShortcuts(
            List<KeyboardShortcutGroup> groups, Menu menu, int deviceId) {
        super.onProvideKeyboardShortcuts(groups, menu, deviceId);
        KeyboardHelp.add(groups);
    }

    /** The view a mouse's events arrive at, which a drag has to start from (Outward.java). */
    View dragSource() {
        View mouse = layer.view();
        return mouse != null ? mouse : getWindow().getDecorView();
    }

    /** apps/zalor-android/src/video_float.rs calls it. */
    public VideoFloat videoFloat() {
        return video;
    }

    /** Called from the Rust thread (apps/zalor-android/src/voice_controls.rs). */
    public VoiceControls voiceControls() {
        return voiceControls;
    }

    /** Called from the Rust thread (apps/zalor-android/src/check.rs). */
    public DeviceCheck deviceCheck() {
        if (deviceCheck == null) {
            deviceCheck = new DeviceCheck(this);
        }
        return deviceCheck;
    }

    private DeviceCheck deviceCheck;

    /** Called from the Rust thread (apps/zalor-android/src/stopped.rs). */
    public StoppedNotice stoppedNotice() {
        return new StoppedNotice(this);
    }

    /** Called from the Rust thread (apps/zalor-android/src/vault.rs). */
    public Vault vault() {
        return vault;
    }

    /** Called from the Rust thread (apps/zalor-android/src/chat_windows.rs). */
    public boolean largeScreen() {
        return getResources().getConfiguration().smallestScreenWidthDp >= 600;
    }

    /** Called from the Rust thread (apps/zalor-android/src/chat_windows.rs). */
    public boolean openChatWindow(String account, String conv) {
        return ChatWindowActivity.open(this, account, conv);
    }

    /** Called from apps/zalor-android/src/chat_windows.rs, on any thread. */
    public boolean hasChatWindows() {
        return ChatWindowActivity.any(this);
    }

    /** Called from apps/zalor-android/src/chat_windows.rs, on any thread. */
    public boolean hasOtherChatViews() {
        return BubbleActivity.anyOpen() || ChatHeads.any();
    }

    /** Called from apps/zalor-android/src/chat_windows.rs, on any thread. */
    public void closeChatWindows() {
        ChatWindowActivity.closeAll(this);
    }

    /** Called from apps/zalor-android/src/chat_windows.rs. */
    public void forgetChatWindows() {
        ChatWindowActivity.forget(this);
    }

    /** Called from the Rust thread (apps/zalor-android/src/platform.rs). */
    public FileActions files() {
        return files;
    }

    /** Called from the Rust thread (apps/zalor-android/src/guard.rs). */
    public Guard guard() {
        return guard;
    }

    /** Called from the Rust thread (apps/zalor-android/src/backups.rs). */
    public BackupFolder backups() {
        return backups;
    }

    /** Home, or another app: a running call goes on in a small floating window. */
    @Override
    protected void onUserLeaveHint() {
        super.onUserLeaveHint();
        // A permission question is no leaving; the pickers say so themselves (FileActions).
        if (!Permissions.asking()) {
            Pip.leaving(this);
        }
    }

    /** Fully in front again, whatever the small window reported on its way out. */
    @Override
    protected void onResume() {
        super.onResume();
        Pip.nativePictureInPicture(isInPictureInPictureMode());
    }

    @Override
    public void onPictureInPictureModeChanged(boolean on, Configuration configuration) {
        super.onPictureInPictureModeChanged(on, configuration);
        Pip.nativePictureInPicture(on);
        report(configuration);
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        Notify.open(intent);
        CallNotify.opened(intent);
        files.receive(intent);
        link(intent);
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (!backups.onResult(requestCode, resultCode, data)) {
            files.onResult(requestCode, resultCode, data);
        }
    }

    public void imeStart(
            int epoch, String text, int start, int end, boolean password, int kind) {
        runOnUiThread(() -> ime.start(epoch, text, start, end, password, kind));
    }

    public void imeSelect(int epoch, int start, int end) {
        runOnUiThread(() -> ime.select(epoch, start, end));
    }

    public void imeHandwrite() {
        runOnUiThread(() -> ime.handwrite());
    }

    public void imeShow() {
        runOnUiThread(() -> ime.show());
    }

    public void imeStop() {
        runOnUiThread(() -> ime.stop());
    }
}
