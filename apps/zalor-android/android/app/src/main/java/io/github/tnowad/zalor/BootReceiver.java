package io.github.tnowad.zalor;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;

/**
 * "Start after restart", off unless the user turned it on. BOOT_COMPLETED comes after the first
 * unlock, and lets a specialUse service start (Android 14 and 15 refuse other types here).
 */
public final class BootReceiver extends BroadcastReceiver {
    @Override
    public void onReceive(Context context, Intent intent) {
        if (Intent.ACTION_BOOT_COMPLETED.equals(intent.getAction())) {
            HeadlessStart.request(context, HeadlessStart.BOOT, null);
        }
    }
}
