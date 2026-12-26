package io.github.tnowad.zalor;

import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.util.Log;
import android.widget.Toast;

import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.LinkedHashSet;
import java.util.Set;
import java.util.function.Consumer;

/**
 * A transparent activity for what a chat head's panel cannot do without one: a picker or a save
 * dialog, and opening another app. It has a task of its own, so the main window is not brought
 * forward. The panel stands aside while it shows and comes back with the answer, which reaches
 * the chat's surface as any picked file does; where the chat is gone by then, the copies are
 * dropped (FileActions). Not exported.
 *
 * <p>The grant to read what was picked, or to write where it was saved, lasts only as long as
 * this activity: it goes to the back and stays until the copy has ended.
 */
public final class HeadTrampolineActivity extends Activity {
    private static final String TAG = "zalor-heads";
    /** Whether an answer is waited for, across a recreation. */
    private static final String PICKING = "picking";
    private static final String CODE = "code";
    private static final String FROM = "from";
    /** A copy that takes longer is left to fail, and the user is told. */
    private static final long HOLD_AT_MOST = 5 * 60_000;

    /** What the activity being started is to do. Main thread. */
    private static final ArrayDeque<Consumer<FileActions>> WAITING = new ArrayDeque<>();

    /** The screens the opened chat is set aside for. Main thread. */
    private static final Set<HeadTrampolineActivity> UP = new LinkedHashSet<>();

    private FileActions files;
    private boolean picking;
    private boolean left;
    private int code;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final Runnable giveUp = () -> {
        Toast.makeText(getApplicationContext(), R.string.head_copy_too_slow, Toast.LENGTH_LONG)
                .show();
        finish();
    };

    /** Main thread. {@code from}: the chat whose head asks. */
    static void run(Context context, String from, Consumer<FileActions> asked) {
        Consumer<FileActions> what = files -> {
            files.from = from;
            asked.accept(files);
        };
        WAITING.add(what);
        try {
            context.startActivity(new Intent(context, HeadTrampolineActivity.class)
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK
                            | Intent.FLAG_ACTIVITY_MULTIPLE_TASK
                            | Intent.FLAG_ACTIVITY_NO_ANIMATION));
        } catch (RuntimeException e) {
            WAITING.remove(what);
            FileActions.couldNotStart(from);
            Log.w(TAG, "cannot leave the panel: " + e.getClass().getSimpleName());
        }
    }

    /** Whether the opened chat is to stand aside. Main thread. */
    static boolean up() {
        return !UP.isEmpty();
    }

    /**
     * Gives up every picker still waiting, such as one left behind with Home: its request is
     * answered with nothing. Main thread.
     */
    static void abandon() {
        for (HeadTrampolineActivity it : new ArrayList<>(UP)) {
            UP.remove(it);
            it.left = false;
            if (it.picking) {
                it.picking = false;
                it.finishActivity(it.code);
                it.files.onResult(it.code, RESULT_CANCELED, null);
            }
            it.finish();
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
        files.from = saved == null ? null : saved.getString(FROM);
        picking = saved != null && saved.getBoolean(PICKING);
        code = saved == null ? 0 : saved.getInt(CODE);
        Consumer<FileActions> what = saved == null ? WAITING.poll() : null;
        if (what == null) {
            if (!picking) {
                finish();
                return;
            }
            UP.add(this);
            ChatHeads.standAside();
            return;
        }
        UP.add(this);
        ChatHeads.standAside();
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
            this.code = code;
        } else {
            left = true;
        }
    }

    @Override
    protected void onActivityResult(int code, int result, Intent data) {
        super.onActivityResult(code, result, data);
        picking = false;
        if (files == null) {
            finish();
            return;
        }
        files.onResult(code, result, data);
        // The chat comes back now; the copy goes on behind the app under it.
        if (UP.remove(this)) {
            ChatHeads.standAside();
        }
        moveTaskToBack(true);
        main.postDelayed(giveUp, HOLD_AT_MOST);
        files.whenIdle(this::finish);
    }

    @Override
    protected void onSaveInstanceState(Bundle out) {
        super.onSaveInstanceState(out);
        out.putBoolean(PICKING, picking);
        out.putInt(CODE, code);
        out.putString(FROM, files == null ? null : files.from);
    }

    @Override
    protected void onDestroy() {
        main.removeCallbacks(giveUp);
        // After another app was opened the panel must not come back over it.
        if (isFinishing() && left) {
            ChatHeads.collapsePanel();
        }
        if (UP.remove(this)) {
            ChatHeads.standAside();
        }
        if (files != null) {
            files.release();
        }
        super.onDestroy();
    }
}
