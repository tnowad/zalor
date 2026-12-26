package io.github.tnowad.zalor.probe;

import android.content.Context;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.graphics.Color;
import android.graphics.PixelFormat;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewConfiguration;
import android.view.WindowManager;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.TextView;

/** A draggable TYPE_APPLICATION_OVERLAY panel with the S5 audio buttons. */
final class Overlay {
    private static View shown;

    private Overlay() {}

    static void show(Context app) {
        if (shown != null) {
            return;
        }
        WindowManager windows = app.getSystemService(WindowManager.class);
        WindowManager.LayoutParams at = new WindowManager.LayoutParams(
                WindowManager.LayoutParams.WRAP_CONTENT, WindowManager.LayoutParams.WRAP_CONTENT,
                WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
                WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE, PixelFormat.TRANSLUCENT);
        at.gravity = Gravity.TOP | Gravity.START;
        at.x = 40;
        at.y = 200;
        LinearLayout panel = new LinearLayout(app);
        panel.setOrientation(LinearLayout.VERTICAL);
        panel.setBackgroundColor(0xEE202840);
        panel.setPadding(16, 16, 16, 16);
        TextView handle = new TextView(app);
        handle.setText("== drag here ==");
        handle.setTextColor(Color.WHITE);
        handle.setPadding(24, 24, 24, 24);
        handle.setOnTouchListener(drag(app, windows, panel, at));
        panel.addView(handle);
        button(app, panel, "1 play, direct", () -> Audio.run(app, "direct", false, null));
        button(app, panel, "2 record, direct", () -> Audio.run(app, "direct", true, null));
        button(app, panel, "3 play, FGS from tap", () -> service(app, "fgs-from-tap", false));
        button(app, panel, "4 record, FGS from tap", () -> service(app, "fgs-from-tap", true));
        button(app, panel, "5 play, via activity", () -> trampoline(app, false));
        button(app, panel, "6 record, via activity", () -> trampoline(app, true));
        button(app, panel, "close", () -> hide(app));
        try {
            windows.addView(panel, at);
        } catch (RuntimeException e) {
            P.log(app, "S5", "cannot add the overlay window: " + e);
            return;
        }
        shown = panel;
        P.log(app, "S5", "overlay shown " + P.state(app));
    }

    static void hide(Context app) {
        if (shown != null) {
            app.getSystemService(WindowManager.class).removeView(shown);
            shown = null;
        }
    }

    private static void button(Context app, LinearLayout panel, String words, Runnable tap) {
        Button b = new Button(app);
        b.setText(words);
        b.setAllCaps(false);
        b.setOnClickListener(v -> tap.run());
        panel.addView(b);
    }

    private static void service(Context app, String path, boolean record) {
        P.log(app, "S5", path + ": tap, starting a foreground service " + P.state(app));
        try {
            app.startForegroundService(new Intent(app, AudioService.class)
                    .putExtra(AudioService.RECORD, record)
                    .putExtra(AudioService.PATH, path)
                    .putExtra(AudioService.TYPE, record
                            ? ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE
                            : ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK));
        } catch (RuntimeException e) {
            P.log(app, "S5", path + ": FAILED to start the service: " + e);
        }
    }

    private static void trampoline(Context app, boolean record) {
        P.log(app, "S5", "via-activity: tap " + P.state(app));
        try {
            app.startActivity(new Intent(app, TrampolineActivity.class)
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                    .putExtra(AudioService.RECORD, record));
        } catch (RuntimeException e) {
            P.log(app, "S5", "via-activity: FAILED to start the activity: " + e);
        }
    }

    private static View.OnTouchListener drag(Context app, WindowManager windows, View panel,
            WindowManager.LayoutParams at) {
        int slop = ViewConfiguration.get(app).getScaledTouchSlop();
        float[] down = new float[4];
        return (v, e) -> {
            if (e.getAction() == MotionEvent.ACTION_DOWN) {
                down[0] = e.getRawX();
                down[1] = e.getRawY();
                down[2] = at.x;
                down[3] = at.y;
            } else if (e.getAction() == MotionEvent.ACTION_MOVE) {
                float dx = e.getRawX() - down[0];
                float dy = e.getRawY() - down[1];
                if (Math.hypot(dx, dy) > slop) {
                    at.x = (int) (down[2] + dx);
                    at.y = (int) (down[3] + dy);
                    windows.updateViewLayout(panel, at);
                }
            }
            return true;
        };
    }
}
