package io.github.tnowad.zalor;

import android.content.Context;
import android.content.ContextWrapper;

/**
 * What the Rust side takes from {@link ZalorActivity} and needs no window for, when a service
 * starts it instead (apps/zalor-android/src/host.rs).
 */
public final class HeadlessHost extends ContextWrapper {
    HeadlessHost(Context context) {
        super(context.getApplicationContext());
    }

    public String filesPath() {
        return getFilesDir().getAbsolutePath();
    }

    /** As AConfiguration gives it: the language code, or empty. */
    public String language() {
        return getResources().getConfiguration().getLocales().get(0).getLanguage();
    }

    public Vault vault() {
        return new Vault();
    }

    public StoppedNotice stoppedNotice() {
        return new StoppedNotice(this);
    }

    public BackupFolder backups() {
        return new BackupFolder(this);
    }

    /** With no window there is none to open a chat window from (chat_windows.rs). */
    public boolean largeScreen() {
        return false;
    }

    public boolean openChatWindow(String account, String conv) {
        return false;
    }

    /** Android may have brought one back by itself, with no main window. */
    public boolean hasChatWindows() {
        return ChatWindowActivity.any(this);
    }

    public boolean hasOtherChatViews() {
        return BubbleActivity.anyOpen() || ChatHeads.any();
    }

    public void closeChatWindows() {
        ChatWindowActivity.closeAll(this);
    }

    public void forgetChatWindows() {
        ChatWindowActivity.forget(this);
    }
}
