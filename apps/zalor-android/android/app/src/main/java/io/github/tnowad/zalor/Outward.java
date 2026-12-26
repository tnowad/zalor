package io.github.tnowad.zalor;

import android.content.ActivityNotFoundException;
import android.content.ClipData;
import android.content.ClipDescription;
import android.content.Intent;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Point;
import android.net.Uri;
import android.os.Build;
import android.view.View;

import java.util.List;

/**
 * What leaves zalor at the user's own hand: a drag to another app, and Android's Translate and
 * Define on selected text (crates/zalor-ui/src/platform/outward.rs).
 */
final class Outward {
    /** Binder carries about a megabyte; a selection is never near it. */
    private static final int MAX_TEXT = 20_000;

    private Outward() {}

    /** UI thread, while a pointer is down. {@code uris} is empty (or null) for text. */
    static void drag(ZalorActivity activity, List<Uri> uris, String text) {
        boolean files = uris != null && !uris.isEmpty();
        ClipData data = files
                ? ClipData.newUri(activity.getContentResolver(), "zalor", uris.get(0))
                : ClipData.newPlainText("zalor", clip(text));
        for (int i = 1; files && i < uris.size(); i++) {
            data.addItem(activity.getContentResolver(), new ClipData.Item(uris.get(i)));
        }
        View from = activity.dragSource();
        float density = activity.getResources().getDisplayMetrics().density;
        // The window's own drop listener turns down what carries a local state: its own.
        from.startDragAndDrop(data, new Shadow(from, Math.round(48 * density)), Outward.class,
                View.DRAG_FLAG_GLOBAL | (files ? View.DRAG_FLAG_GLOBAL_URI_READ : 0));
    }

    /** Bit 0: something translates; bit 1: something defines. */
    static int textActions(ZalorActivity activity) {
        if (Build.VERSION.SDK_INT < 29) {
            return 0;
        }
        int found = 0;
        if (intent(0, "a").resolveActivity(activity.getPackageManager()) != null) {
            found |= 1;
        }
        if (intent(1, "a").resolveActivity(activity.getPackageManager()) != null) {
            found |= 2;
        }
        return found;
    }

    static void textAction(ZalorActivity activity, int action, String text) {
        if (Build.VERSION.SDK_INT < 29) {
            return;
        }
        try {
            activity.startActivity(intent(action, clip(text)));
        } catch (ActivityNotFoundException | SecurityException e) {
            // Uninstalled since the buttons were drawn.
        }
    }

    private static Intent intent(int action, String text) {
        return new Intent(action == 0 ? Intent.ACTION_TRANSLATE : Intent.ACTION_DEFINE)
                .setType(ClipDescription.MIMETYPE_TEXT_PLAIN)
                .putExtra(Intent.EXTRA_TEXT, text);
    }

    private static String clip(String text) {
        return text.length() > MAX_TEXT ? text.substring(0, MAX_TEXT) : text;
    }

    /** A dot under the pointer: what is dragged is the other app's to show. */
    private static final class Shadow extends View.DragShadowBuilder {
        private final int side;

        Shadow(View view, int side) {
            super(view);
            this.side = side;
        }

        @Override
        public void onProvideShadowMetrics(Point size, Point touch) {
            size.set(side, side);
            touch.set(side / 2, side / 2);
        }

        @Override
        public void onDrawShadow(Canvas canvas) {
            Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
            paint.setColor(0xcc0068ff);
            canvas.drawCircle(side / 2f, side / 2f, side / 3f, paint);
        }
    }
}
