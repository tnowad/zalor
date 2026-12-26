package io.github.tnowad.zalor;

import android.annotation.TargetApi;
import android.app.Activity;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Person;
import android.content.Intent;
import android.content.pm.ShortcutInfo;
import android.content.pm.ShortcutManager;
import android.graphics.PixelFormat;
import android.graphics.drawable.Icon;
import android.os.Build;
import android.util.Log;
import android.view.Gravity;
import android.view.WindowManager;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.Toast;

import java.util.Collections;

/** SPIKE: two small buttons over the main window that open the second surface. */
final class Spike {
    /** The app's memory when a surface was first asked for, in MB. */
    static int baselineMb;

    private LinearLayout bar;
    private final Activity activity;

    Spike(Activity activity) {
        this.activity = activity;
    }

    void show() {
        activity.getWindow().getDecorView().post(() -> {
            if (bar != null || activity.isFinishing()
                    || activity.getWindow().getDecorView().getWindowToken() == null) {
                return;
            }
            bar = new LinearLayout(activity);
            bar.addView(button("surface", this::open));
            if (Build.VERSION.SDK_INT >= 30) {
                bar.addView(button("bubble", this::bubble));
            }
            WindowManager.LayoutParams params = new WindowManager.LayoutParams(
                    WindowManager.LayoutParams.WRAP_CONTENT,
                    WindowManager.LayoutParams.WRAP_CONTENT,
                    WindowManager.LayoutParams.TYPE_APPLICATION_PANEL,
                    WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE
                            | WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL,
                    PixelFormat.TRANSLUCENT);
            params.gravity = Gravity.TOP | Gravity.CENTER_HORIZONTAL;
            params.y = Math.round(60 * activity.getResources().getDisplayMetrics().density);
            params.token = activity.getWindow().getDecorView().getWindowToken();
            activity.getWindowManager().addView(bar, params);
        });
    }

    void hide() {
        if (bar != null) {
            try {
                activity.getWindowManager().removeViewImmediate(bar);
            } catch (RuntimeException e) {
                // Gone with the activity's window.
            }
            bar = null;
        }
    }

    private Button button(String label, Runnable action) {
        Button button = new Button(activity);
        button.setText(label);
        button.setTextSize(11);
        button.setOnClickListener(v -> action.run());
        return button;
    }

    private static void baseline() {
        if (baselineMb == 0) {
            android.os.Debug.MemoryInfo info = new android.os.Debug.MemoryInfo();
            android.os.Debug.getMemoryInfo(info);
            baselineMb = info.getTotalPss() / 1024;
            Log.i("zalor", "spike: before the first surface PSS " + baselineMb + " MB");
        }
    }

    private void open() {
        baseline();
        activity.startActivity(new Intent(activity, SpikeHostActivity.class));
    }

    @TargetApi(30)
    private void bubble() {
        baseline();
        NotificationManager manager = activity.getSystemService(NotificationManager.class);
        NotificationChannel channel = new NotificationChannel(
                "spike", "Spike bubble", NotificationManager.IMPORTANCE_HIGH);
        channel.setAllowBubbles(true);
        manager.createNotificationChannel(channel);
        Icon icon = Icon.createWithResource(activity, R.mipmap.ic_launcher);
        Person person = new Person.Builder().setName("Spike").setImportant(true).build();
        Intent view = new Intent(activity, SpikeBubbleActivity.class)
                .setAction(Intent.ACTION_VIEW);
        activity.getSystemService(ShortcutManager.class).pushDynamicShortcut(
                new ShortcutInfo.Builder(activity, "spike")
                        .setShortLabel("Spike")
                        .setLongLived(true)
                        .setIcon(icon)
                        .setPerson(person)
                        .setIntent(new Intent(view).setClass(activity, ZalorActivity.class))
                        .setCategories(Collections.singleton("io.github.tnowad.zalor.CHAT"))
                        .build());
        PendingIntent open = PendingIntent.getActivity(activity, 1, view,
                PendingIntent.FLAG_UPDATE_CURRENT
                        | (Build.VERSION.SDK_INT >= 31 ? PendingIntent.FLAG_MUTABLE : 0));
        Notification notification = new Notification.Builder(activity, "spike")
                .setSmallIcon(R.drawable.ic_notify)
                .setShortcutId("spike")
                .setStyle(new Notification.MessagingStyle(
                        new Person.Builder().setName("You").build())
                        .addMessage("Open the bubble", System.currentTimeMillis(), person))
                .setBubbleMetadata(new Notification.BubbleMetadata.Builder(open, icon)
                        .setDesiredHeight(600)
                        .setAutoExpandBubble(true)
                        .build())
                .build();
        manager.notify("spike", 9001, notification);
        Toast.makeText(activity, "Bubble posted. None? Allow bubbles for this app in Settings.",
                Toast.LENGTH_LONG).show();
    }
}
