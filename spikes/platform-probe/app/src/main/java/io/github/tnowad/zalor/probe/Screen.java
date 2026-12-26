package io.github.tnowad.zalor.probe;

import android.app.Activity;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Intent;
import android.graphics.Insets;
import android.graphics.Typeface;
import android.os.Build;
import android.os.Bundle;
import android.os.SystemClock;
import android.view.WindowInsets;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

/** A probe's screen: its buttons, then the shared log with copy, share and clear. */
abstract class Screen extends Activity {
    private LinearLayout column;
    private TextView log;
    private final Runnable refresh = this::refresh;

    /** Adds the probe's own buttons. */
    abstract void build();

    @Override
    protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        P.channels(this);
        column = new LinearLayout(this);
        column.setOrientation(LinearLayout.VERTICAL);
        column.setPadding(24, 24, 24, 24);
        ScrollView scroll = new ScrollView(this);
        scroll.addView(column);
        // Edge to edge is forced at this target from Android 15.
        if (Build.VERSION.SDK_INT >= 30) {
            scroll.setOnApplyWindowInsetsListener((v, insets) -> {
                Insets bars = insets.getInsets(WindowInsets.Type.systemBars());
                v.setPadding(bars.left, bars.top, bars.right, bars.bottom);
                return insets;
            });
        }
        setContentView(scroll);
        build();
        button("Copy log", () -> {
            getSystemService(ClipboardManager.class)
                    .setPrimaryClip(ClipData.newPlainText("probe log", P.read(this)));
        });
        button("Share log", () -> startActivity(Intent.createChooser(
                new Intent(Intent.ACTION_SEND).setType("text/plain")
                        .putExtra(Intent.EXTRA_TEXT, P.read(this)), "Share log")));
        button("Clear log", () -> P.clear(this));
        log = text("");
        log.setTypeface(Typeface.MONOSPACE);
        log.setTextSize(11);
        log.setTextIsSelectable(true);
    }

    TextView text(String words) {
        TextView view = new TextView(this);
        view.setText(words);
        column.addView(view);
        return view;
    }

    Button button(String words, Runnable tap) {
        Button b = new Button(this);
        b.setText(words);
        b.setAllCaps(false);
        b.setOnClickListener(v -> tap.run());
        column.addView(b);
        return b;
    }

    void refresh() {
        log.setText(P.read(this));
    }

    @Override
    protected void onStart() {
        super.onStart();
        P.visible++;
        P.LISTENERS.add(refresh);
        refresh();
    }

    @Override
    protected void onStop() {
        P.LISTENERS.remove(refresh);
        if (--P.visible == 0) {
            P.hiddenAt = SystemClock.elapsedRealtime();
        }
        super.onStop();
    }
}
