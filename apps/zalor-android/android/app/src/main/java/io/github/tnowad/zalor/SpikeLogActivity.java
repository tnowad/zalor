package io.github.tnowad.zalor;

import android.app.Activity;
import android.content.Intent;
import android.os.Bundle;
import android.view.View;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.text.SimpleDateFormat;
import java.util.Date;
import java.util.Locale;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/** Spike S3/S4: the journal on screen, and the buttons that start a run of demo messages. */
public final class SpikeLogActivity extends Activity {
    private static final Pattern DUE = Pattern.compile("due=(\\d+)");
    private TextView text;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        LinearLayout column = new LinearLayout(this);
        column.setOrientation(LinearLayout.VERTICAL);
        column.setFitsSystemWindows(true);
        column.addView(button("Start 8 h run (every 30 min)", v -> run(16, 30 * 60_000L)));
        column.addView(button("Quick run (every 2 min, 3 times)", v -> run(3, 2 * 60_000L)));
        column.addView(button("Refresh", v -> show()));
        column.addView(button("Share log", v -> share()));
        column.addView(button("Clear log", v -> {
            SpikeLog.file(this).delete();
            show();
        }));
        text = new TextView(this);
        text.setTextIsSelectable(true);
        text.setTextSize(11);
        ScrollView scroll = new ScrollView(this);
        scroll.addView(text);
        column.addView(scroll);
        setContentView(column);
    }

    @Override
    protected void onResume() {
        super.onResume();
        show();
    }

    private Button button(String label, View.OnClickListener click) {
        Button button = new Button(this);
        button.setText(label);
        button.setOnClickListener(click);
        return button;
    }

    private void run(int count, long step) {
        if (Notify.get() == null) {
            SpikeLog.add(this, "run not started: open zalor spike runtime first");
        } else {
            SpikeAlarm.start(this, count, step);
        }
        show();
    }

    private void share() {
        startActivity(Intent.createChooser(new Intent(Intent.ACTION_SEND)
                .setType("text/plain")
                .putExtra(Intent.EXTRA_TEXT, report()), "Share the spike log"));
    }

    private void show() {
        text.setText(report());
    }

    /** The journal with readable times; `due=` millis become times too. */
    private String report() {
        SimpleDateFormat time = new SimpleDateFormat("MM-dd HH:mm:ss.SSS", Locale.ROOT);
        StringBuilder out = new StringBuilder();
        try {
            for (String line : Files.readAllLines(SpikeLog.file(this).toPath(),
                    StandardCharsets.UTF_8)) {
                String[] parts = line.split("\t", 3);
                if (parts.length < 3) {
                    continue;
                }
                Matcher due = DUE.matcher(parts[2]);
                StringBuffer said = new StringBuffer();
                while (due.find()) {
                    due.appendReplacement(said,
                            "due=" + time.format(new Date(Long.parseLong(due.group(1)))));
                }
                due.appendTail(said);
                out.append(time.format(new Date(Long.parseLong(parts[0]))))
                        .append(" [").append(parts[1]).append("] ").append(said).append('\n');
            }
        } catch (IOException e) {
            return "Nothing logged yet.";
        }
        return out.toString();
    }
}
