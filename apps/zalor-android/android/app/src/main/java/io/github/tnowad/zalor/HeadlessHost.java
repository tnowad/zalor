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

    public ChatViews chatViews() {
        return new ChatViews(this);
    }
}
