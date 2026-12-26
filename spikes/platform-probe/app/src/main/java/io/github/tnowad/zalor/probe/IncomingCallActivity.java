package io.github.tnowad.zalor.probe;

import android.content.Intent;
import android.os.Build;
import android.os.Bundle;
import android.view.WindowManager;

/** The full-screen intent's target, over the lock screen; native views only. */
public final class IncomingCallActivity extends Screen {
    private static IncomingCallActivity shown;
    private boolean answerWanted;

    static void close() {
        if (shown != null) {
            // Once connected the screen stays for hang up and routes; gone only with the call.
            if (CallService.running == null) {
                shown.finish();
            }
        }
    }

    @Override
    @SuppressWarnings("deprecation") // window flags before Android 8.1
    protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        if (Build.VERSION.SDK_INT < 27) {
            getWindow().addFlags(WindowManager.LayoutParams.FLAG_SHOW_WHEN_LOCKED
                    | WindowManager.LayoutParams.FLAG_TURN_SCREEN_ON);
        }
        shown = this;
        answerWanted = getIntent().getBooleanExtra(CallService.ANSWER, false);
        P.log(this, "S7", "call screen opened " + P.state(this));
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        answerWanted = intent.getBooleanExtra(CallService.ANSWER, false);
    }

    @Override
    void build() {
        text("Test Caller\nFake call");
        button("Answer", () -> CallService.command(this, CallService.ANSWER, "call screen"));
        button("Decline / hang up", () -> {
            CallService.command(this, CallService.HANGUP, "call screen");
            finish();
        });
        button("Next audio route",
                () -> CallService.command(this, CallService.ROUTE, "call screen"));
    }

    @Override
    protected void onResume() {
        super.onResume();
        if (answerWanted) {
            answerWanted = false;
            CallService.command(this, CallService.ANSWER, "notification");
        }
    }

    @Override
    protected void onDestroy() {
        if (shown == this) {
            shown = null;
        }
        super.onDestroy();
    }
}
