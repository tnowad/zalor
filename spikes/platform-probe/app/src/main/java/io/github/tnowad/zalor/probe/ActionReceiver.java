package io.github.tnowad.zalor.probe;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;

/** The buttons of the notifications. Not exported. */
public final class ActionReceiver extends BroadcastReceiver {
    @Override
    public void onReceive(Context context, Intent intent) {
        String action = intent.getAction();
        if (Messages.REPLY.equals(action) || Messages.READ.equals(action)) {
            Messages.received(context, intent);
        } else if (CallService.HANGUP.equals(action)) {
            CallService.command(context, action, intent.getStringExtra(CallService.FROM));
        }
    }
}
