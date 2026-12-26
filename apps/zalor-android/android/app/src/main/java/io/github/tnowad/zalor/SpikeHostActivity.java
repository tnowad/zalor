package io.github.tnowad.zalor;

import android.app.Activity;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.os.Bundle;
import android.os.Debug;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.util.Log;
import android.view.Gravity;
import android.view.ViewGroup;
import android.view.WindowManager;
import android.widget.Button;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.TextView;
import android.widget.Toast;

/**
 * SPIKE: the second surface in a window over the lower half of the app, whose main window stays
 * live and takes the touches above it. Readout of frame times and memory, and the 50
 * create/destroy cycles.
 */
public class SpikeHostActivity extends Activity {
    private static final String TAG = "zalor";
    private static final int CYCLES = 50;

    private final Handler main = new Handler(Looper.getMainLooper());
    private FrameLayout stage;
    private SpikeHostView host;
    private TextView readout;
    private String cycles = "";
    private boolean cycling;
    private int done;
    private int ticks;

    /** Whether this is the floating half-screen window (the bubble sizes itself). */
    boolean floating() {
        return true;
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        if (floating()) {
            android.view.Window window = getWindow();
            window.clearFlags(WindowManager.LayoutParams.FLAG_DIM_BEHIND);
            window.addFlags(WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL);
            window.setLayout(ViewGroup.LayoutParams.MATCH_PARENT,
                    getResources().getDisplayMetrics().heightPixels * 55 / 100);
            window.setGravity(Gravity.BOTTOM);
            setFinishOnTouchOutside(false);
        }
        getWindow().setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE);

        LinearLayout page = new LinearLayout(this);
        page.setOrientation(LinearLayout.VERTICAL);
        page.setBackgroundColor(0xff202020);
        page.setFitsSystemWindows(true);
        LinearLayout row = new LinearLayout(this);
        row.addView(button("next chat", () -> {
            if (host != null && host.handle() != 0) {
                SpikeHostView.nativeNextChat(host.handle());
            }
        }));
        row.addView(button("50 cycles", this::startCycles));
        row.addView(button("reset", () -> SpikeHostView.nativeStats(true)));
        row.addView(button("copy", () -> {
            getSystemService(ClipboardManager.class).setPrimaryClip(
                    ClipData.newPlainText("spike", readout.getText()));
            Toast.makeText(this, "copied", Toast.LENGTH_SHORT).show();
        }));
        row.addView(button("close", this::finish));
        page.addView(row);
        readout = new TextView(this);
        readout.setTextSize(10);
        readout.setTextColor(0xffffffff);
        // Not for the screen reader: it changes every second.
        readout.setImportantForAccessibility(
                android.view.View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        page.addView(readout);
        stage = new FrameLayout(this);
        page.addView(stage, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, 0, 1));
        setContentView(page);
        add();
        main.post(this::tick);
    }

    private Button button(String label, Runnable action) {
        Button button = new Button(this);
        button.setText(label);
        button.setTextSize(11);
        button.setOnClickListener(v -> action.run());
        button.setLayoutParams(new LinearLayout.LayoutParams(
                0, ViewGroup.LayoutParams.WRAP_CONTENT, 1));
        return button;
    }

    private void add() {
        ImeView ime = new ImeView(this, null);
        host = new SpikeHostView(this, ime);
        stage.addView(host, new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));
        stage.addView(ime, new FrameLayout.LayoutParams(1, 1));
    }

    /** Takes the surface away: surfaceDestroyed runs before this returns. */
    private void remove() {
        stage.removeAllViews();
        host = null;
    }

    static String memory() {
        Debug.MemoryInfo info = new Debug.MemoryInfo();
        Debug.getMemoryInfo(info);
        int total = info.getTotalPss() / 1024;
        String graphics = info.getMemoryStat("summary.graphics");
        String text = "memory: PSS " + total + " MB";
        if (graphics != null) {
            text += " (graphics " + Integer.parseInt(graphics) / 1024 + " MB)";
        }
        if (Spike.baselineMb > 0) {
            text += ", before the surface " + Spike.baselineMb + " MB, extra "
                    + (total - Spike.baselineMb) + " MB";
        }
        return text;
    }

    private void tick() {
        if (isDestroyed()) {
            return;
        }
        String memory = memory();
        readout.setText(SpikeHostView.nativeStats(false) + "\n" + memory
                + (cycles.isEmpty() ? "" : "\n" + cycles));
        if (++ticks % 5 == 0) {
            Log.i(TAG, "spike: " + memory);
        }
        main.postDelayed(this::tick, 1000);
    }

    private void startCycles() {
        if (cycling) {
            return;
        }
        cycling = true;
        done = 0;
        cycles = "cycles: 0/" + CYCLES;
        Log.i(TAG, "spike: cycles start, " + memory());
        cycle(SystemClock.uptimeMillis());
    }

    /** Waits for the surface to have drawn, takes it away and makes the next. */
    private void cycle(long since) {
        if (isDestroyed()) {
            return;
        }
        boolean drawn = host != null && host.handle() != 0
                && SpikeHostView.nativeFrames(host.handle()) >= 1;
        if (!drawn) {
            if (SystemClock.uptimeMillis() - since > 10_000) {
                cycles = "cycles: FAIL, no frame within 10 s after " + done;
                Log.e(TAG, "spike: " + cycles);
                cycling = false;
                return;
            }
            main.postDelayed(() -> cycle(since), 100);
            return;
        }
        if (done == CYCLES) {
            cycles = "cycles: " + CYCLES + "/" + CYCLES + " done";
            Log.i(TAG, "spike: " + cycles + ", " + memory());
            cycling = false;
            return;
        }
        remove();
        add();
        done++;
        cycles = "cycles: " + done + "/" + CYCLES;
        Log.i(TAG, "spike: " + cycles + ", " + memory());
        main.postDelayed(() -> cycle(SystemClock.uptimeMillis()), 200);
    }

    @Override
    protected void onDestroy() {
        remove();
        super.onDestroy();
    }
}
