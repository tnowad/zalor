package io.github.tnowad.zalor;

import android.app.NotificationManager;
import android.app.RemoteInput;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.os.Bundle;

/** The buttons of the notifications. Not exported: only our own PendingIntents reach it. */
public final class NotificationActionReceiver extends BroadcastReceiver {
    @Override
    public void onReceive(Context context, Intent intent) {
        Notify notify = Notify.get();
        if (notify == null) {
            // The process that posted it is gone, and the connection with it.
            NotificationManager manager = context.getSystemService(NotificationManager.class);
            manager.cancelAll();
            if (Notify.ACTION_REPLY.equals(intent.getAction())) {
                // The typed reply was not sent: say so.
                Notify.replyLost(context, manager);
            }
            return;
        }
        String action = intent.getAction();
        if (CallPip.ACTION.equals(action)) {
            CallPip.nativeCallButton(intent.getIntExtra(CallPip.EXTRA_BUTTON, -1));
            return;
        }
        String conv = intent.getStringExtra(Notify.EXTRA_CONV);
        if (Notify.ACTION_DECLINE.equals(action)) {
            Notify.nativeDecline(intent.getIntExtra(Notify.EXTRA_CALL, 0));
            notify.callOver("", "");
        } else if (conv == null) {
            return;
        } else if (Notify.ACTION_DISMISS.equals(action)) {
            Notify.nativeDismissed(conv);
            notify.cancel(conv);
        } else if (Notify.ACTION_READ.equals(action)) {
            if (Notify.nativeMarkRead(conv)) {
                notify.cancel(conv);
            } else {
                notify.failed(conv);
            }
        } else if (Notify.ACTION_REPLY.equals(action)) {
            Bundle results = RemoteInput.getResultsFromIntent(intent);
            CharSequence text = results == null ? null : results.getCharSequence(Notify.KEY_REPLY);
            if (text != null && Notify.nativeReply(conv, text.toString())) {
                notify.cancel(conv);
            } else {
                notify.failed(conv);
            }
        }
    }
}
