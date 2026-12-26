package io.github.tnowad.zalor;

import android.app.NotificationManager;
import android.app.RemoteInput;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.os.Bundle;

import java.util.function.BooleanSupplier;

/** The buttons of the notifications. Not exported: only our own PendingIntents reach it. */
public final class NotificationActionReceiver extends BroadcastReceiver {
    @Override
    public void onReceive(Context context, Intent intent) {
        Notify notify = Notify.get();
        if (notify == null || !HeadlessStart.running()) {
            // The process that posted it is gone, and the connection with it.
            without(context, intent);
            return;
        }
        if (Pip.videoButton(intent)) {
            return;
        }
        if (CallNotify.received(notify, intent)) {
            return;
        }
        String action = intent.getAction();
        if (Notify.ACTION_CANCEL_TRANSFERS.equals(action)) {
            Notify.nativeCancelTransfers();
            return;
        }
        String conv = intent.getStringExtra(Notify.EXTRA_CONV);
        if (conv == null) {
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
        } else if (Notify.ACTION_MUTE.equals(action)) {
            if (Notify.nativeMute(conv)) {
                notify.cancel(conv);
            } else {
                notify.failed(conv);
            }
        } else if (Notify.ACTION_LIKE.equals(action)) {
            String msg = intent.getStringExtra(Notify.EXTRA_MSG);
            if (msg != null && Notify.nativeLike(conv, msg)) {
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

    /**
     * A button pressed with nothing running: zalor is started if it may be and the action done
     * once it is connected, with the same rules (app lock, hidden chats). If not, it says so.
     */
    private static void without(Context context, Intent intent) {
        String action = intent.getAction();
        String conv = intent.getStringExtra(Notify.EXTRA_CONV);
        BooleanSupplier work = conv == null ? null : work(action, conv, intent);
        if (work == null) {
            // A swipe needs nothing done; a call or a transfer ended with the process.
            if (!Notify.ACTION_DISMISS.equals(action)) {
                StoppedNotice.cancelOthers(
                        context.getSystemService(NotificationManager.class));
            }
            return;
        }
        Context app = context.getApplicationContext();
        HeadlessStart.perform(app, () -> {
            boolean done = work.getAsBoolean();
            if (done) {
                Notify.get().cancel(conv);
            }
            return done;
        }, () -> Notify.notDone(app, conv));
    }

    /** What the button asks of the client; true once done. Null for what needs none. */
    private static BooleanSupplier work(String action, String conv, Intent intent) {
        if (Notify.ACTION_READ.equals(action)) {
            return () -> Notify.nativeMarkRead(conv);
        }
        if (Notify.ACTION_MUTE.equals(action)) {
            return () -> Notify.nativeMute(conv);
        }
        if (Notify.ACTION_LIKE.equals(action)) {
            String msg = intent.getStringExtra(Notify.EXTRA_MSG);
            return msg == null ? null : () -> Notify.nativeLike(conv, msg);
        }
        if (Notify.ACTION_REPLY.equals(action)) {
            Bundle results = RemoteInput.getResultsFromIntent(intent);
            CharSequence text = results == null ? null : results.getCharSequence(Notify.KEY_REPLY);
            return text == null ? null : () -> Notify.nativeReply(conv, text.toString());
        }
        return null;
    }
}
