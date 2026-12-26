package io.github.tnowad.zalor;

import android.graphics.Bitmap;
import android.graphics.BitmapShader;
import android.graphics.Canvas;
import android.graphics.LinearGradient;
import android.graphics.Matrix;
import android.graphics.Paint;
import android.graphics.Shader;

/**
 * Draws the picture of a chat or a person without a photo of its own, as the app does: initials
 * on a colour, or a group's composite. Rust says what goes where (zalor_ui::notify_faces): a
 * tile a line, tab separated. The first fills the bitmap, the others are round.
 */
final class Faces {
    private static final int CANVAS = 192;

    private Faces() {}

    static Bitmap draw(String spec) {
        Bitmap out = Bitmap.createBitmap(CANVAS, CANVAS, Bitmap.Config.ARGB_8888);
        Canvas canvas = new Canvas(out);
        for (String line : spec.split("\n")) {
            String[] tile = line.split("\t", -1);
            float x = Float.parseFloat(tile[0]);
            float y = Float.parseFloat(tile[1]);
            float side = Float.parseFloat(tile[2]);
            float font = Float.parseFloat(tile[3]);
            float half = side / 2;
            Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG | Paint.FILTER_BITMAP_FLAG);
            Bitmap photo = tile[4].isEmpty() ? null : Shortcuts.picture(tile[4]);
            if (photo != null) {
                BitmapShader shader =
                        new BitmapShader(photo, Shader.TileMode.CLAMP, Shader.TileMode.CLAMP);
                float scale = side / Math.min(photo.getWidth(), photo.getHeight());
                Matrix matrix = new Matrix();
                matrix.setScale(scale, scale);
                matrix.postTranslate(x + (side - photo.getWidth() * scale) / 2,
                        y + (side - photo.getHeight() * scale) / 2);
                shader.setLocalMatrix(matrix);
                paint.setShader(shader);
            } else {
                paint.setShader(new LinearGradient(0, y + side, 0, y,
                        color(tile[6]), color(tile[7]), Shader.TileMode.CLAMP));
            }
            if (side >= CANVAS) {
                canvas.drawRect(x, y, x + side, y + side, paint);
            } else {
                canvas.drawCircle(x + half, y + half, half, paint);
            }
            if (photo == null && !tile[5].isEmpty()) {
                paint.setShader(null);
                paint.setColor(color(tile[8]));
                paint.setTextSize(font);
                paint.setTextAlign(Paint.Align.CENTER);
                canvas.drawText(tile[5], x + half,
                        y + half - (paint.ascent() + paint.descent()) / 2, paint);
            }
        }
        return out;
    }

    private static int color(String hex) {
        return (int) Long.parseLong(hex, 16);
    }
}
