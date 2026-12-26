package io.github.tnowad.zalor;

import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.BitmapShader;
import android.graphics.Canvas;
import android.graphics.Matrix;
import android.graphics.Paint;
import android.graphics.Shader;
import android.graphics.Typeface;
import android.os.Bundle;
import android.view.View;
import android.view.accessibility.AccessibilityNodeInfo;
import android.widget.Button;

/** One head: the chat's picture or first letter in a circle, with its unread count. */
final class ChatHeadView extends View {
    /** What a screen reader can do with a head besides opening it. */
    interface Actions {
        void dismiss(String conv);

        void otherSide();
    }

    static final int SIZE_DP = 64;
    private static final int CIRCLE_DP = 56;
    private static final int GROUND = 0xFF0068FF;
    private static final int BADGE = 0xFFD91E18;
    /** A picture larger than this is scaled down while read. */
    private static final int PICTURE_PX = 256;

    final String conv;
    private final Actions actions;
    private final Paint ground = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint words = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final float density;
    private final int removeId = View.generateViewId();
    private final int moveId = View.generateViewId();
    private String initial = "";
    private String picturePath = "";
    /** The picture fitted to the circle; null shows the initial. */
    private BitmapShader picture;
    private String badge = "";
    private String removeLabel = "";
    private String moveLabel = "";
    /** The badge is drawn on the side that faces the middle of the screen. */
    private boolean onRight;

    ChatHeadView(Context context, String conv, Actions actions) {
        super(context);
        this.conv = conv;
        this.actions = actions;
        density = context.getResources().getDisplayMetrics().density;
        words.setTextAlign(Paint.Align.CENTER);
        words.setTypeface(Typeface.DEFAULT_BOLD);
        words.setColor(0xFFFFFFFF);
        setFocusable(true);
        setFilterTouchesWhenObscured(true);
        setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_YES);
    }

    void show(String name, String path, int unread, String description, String remove,
            String move) {
        initial = name.isEmpty() ? "" : name.substring(0, name.offsetByCodePoints(0, 1));
        if (!path.equals(picturePath)) {
            picturePath = path;
            picture = path.isEmpty() ? null : fitted(decode(path));
        }
        badge = HeadRules.badge(unread);
        removeLabel = remove;
        moveLabel = move;
        setContentDescription(description);
        invalidate();
    }

    void side(int side) {
        onRight = side == HeadRules.RIGHT;
        invalidate();
    }

    private BitmapShader fitted(Bitmap bitmap) {
        if (bitmap == null) {
            return null;
        }
        BitmapShader shader = new BitmapShader(bitmap, Shader.TileMode.CLAMP,
                Shader.TileMode.CLAMP);
        float middle = SIZE_DP * density / 2;
        float scale = CIRCLE_DP * density / Math.min(bitmap.getWidth(), bitmap.getHeight());
        Matrix fit = new Matrix();
        fit.setScale(scale, scale);
        fit.postTranslate(middle - bitmap.getWidth() * scale / 2,
                middle - bitmap.getHeight() * scale / 2);
        shader.setLocalMatrix(fit);
        return shader;
    }

    private static Bitmap decode(String path) {
        BitmapFactory.Options options = new BitmapFactory.Options();
        options.inJustDecodeBounds = true;
        BitmapFactory.decodeFile(path, options);
        options.inSampleSize = 1;
        while (Math.max(options.outWidth, options.outHeight) / options.inSampleSize
                > PICTURE_PX) {
            options.inSampleSize *= 2;
        }
        options.inJustDecodeBounds = false;
        return BitmapFactory.decodeFile(path, options);
    }

    @Override
    protected void onMeasure(int width, int height) {
        int size = Math.round(SIZE_DP * density);
        setMeasuredDimension(size, size);
    }

    @Override
    protected void onDraw(Canvas canvas) {
        float middle = getWidth() / 2f;
        float radius = CIRCLE_DP * density / 2;
        if (picture != null) {
            ground.setShader(picture);
            canvas.drawCircle(middle, middle, radius, ground);
            ground.setShader(null);
        } else {
            ground.setColor(GROUND);
            canvas.drawCircle(middle, middle, radius, ground);
            words.setTextSize(24 * density);
            canvas.drawText(initial, middle, middle - (words.ascent() + words.descent()) / 2,
                    words);
        }
        if (badge.isEmpty()) {
            return;
        }
        float r = 11 * density;
        words.setTextSize(11 * density);
        float half = Math.max(r, words.measureText(badge) / 2 + 4 * density);
        float cx = onRight ? half : getWidth() - half;
        ground.setColor(BADGE);
        canvas.drawRoundRect(cx - half, 0, cx + half, 2 * r, r, r, ground);
        canvas.drawText(badge, cx, r - (words.ascent() + words.descent()) / 2, words);
    }

    @Override
    public void onInitializeAccessibilityNodeInfo(AccessibilityNodeInfo info) {
        super.onInitializeAccessibilityNodeInfo(info);
        info.setClassName(Button.class.getName());
        info.addAction(new AccessibilityNodeInfo.AccessibilityAction(removeId, removeLabel));
        info.addAction(new AccessibilityNodeInfo.AccessibilityAction(moveId, moveLabel));
    }

    @Override
    public boolean performAccessibilityAction(int action, Bundle arguments) {
        if (action == removeId) {
            actions.dismiss(conv);
            return true;
        }
        if (action == moveId) {
            actions.otherSide();
            return true;
        }
        return super.performAccessibilityAction(action, arguments);
    }
}
