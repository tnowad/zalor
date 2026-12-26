package io.github.tnowad.zalor;

import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.os.Bundle;
import android.util.Log;

import java.util.ArrayDeque;
import java.util.function.Consumer;

/**
 * A transparent activity for what a chat head's panel cannot do without one: a picker or a save
 * dialog, and opening another app. It has a task of its own, so the main window is not brought
 * forward. The panel stands aside while it shows and comes back with the answer, which reaches
 * the chat's surface as any picked file does; where the chat is gone by then, the copies are
 * dropped (FileActions). Not exported.
 */
public final class HeadTrampolineActivity extends Activity {
    private static final String TAG = "zalor-heads";
    /** Whether an answer is waited for, across a recreation. */
    private static final String PICKING = "picking";

    /** What the activity being started is to do. Main thread. */
    private static final ArrayDeque<Consumer<FileActions>> WAITING = new ArrayDeque<>();

    private FileActions files;
    private boolean picking;
    private boolean left;

    /** Main thread. */
    static void run(Context context, Consumer<FileActions> what) {
        WAITING.add(what);
        try {
            context.startActivity(new Intent(context, HeadTrampolineActivity.class)
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK
                            | Intent.FLAG_ACTIVITY_MULTIPLE_TASK
                            | Intent.FLAG_ACTIVITY_NO_ANIMATION));
        } catch (RuntimeException e) {
            WAITING.remove(what);
            Log.w(TAG, "cannot leave the panel: " + e.getClass().getSimpleName());
        }
    }

    @Override
    protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        // A process started anew has no native library here, and nothing that waits.
        if (ChatHeads.running() == null) {
            finish();
            return;
        }
        files = new FileActions(this);
        picking = saved != null && saved.getBoolean(PICKING);
        Consumer<FileActions> what = saved == null ? WAITING.poll() : null;
        if (what == null) {
            if (!picking) {
                finish();
            }
            return;
        }
        ChatHeads.standAside(true);
        what.accept(files);
        files.whenIdle(() -> {
            if (!picking) {
                finish();
            }
        });
    }

    @Override
    public void startActivityForResult(Intent intent, int code, Bundle options) {
        super.startActivityForResult(intent, code, options);
        if (code >= 0) {
            picking = true;
        } else {
            left = true;
        }
    }

    @Override
    protected void onActivityResult(int code, int result, Intent data) {
        super.onActivityResult(code, result, data);
        if (files != null) {
            files.onResult(code, result, data);
        }
        picking = false;
        finish();
    }

    @Override
    protected void onSaveInstanceState(Bundle out) {
        super.onSaveInstanceState(out);
        out.putBoolean(PICKING, picking);
    }

    @Override
    protected void onDestroy() {
        if (isFinishing()) {
            // After another app was opened the panel must not come back over it.
            if (left) {
                ChatHeads.collapsePanel();
            }
            ChatHeads.standAside(false);
        }
        if (files != null) {
            files.release();
        }
        super.onDestroy();
    }
}
