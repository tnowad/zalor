package io.github.tnowad.zalor;

import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.os.Build;
import android.os.Bundle;
import android.text.Editable;
import android.text.InputType;
import android.text.Selection;
import android.view.KeyEvent;
import android.view.View;
import android.widget.Toast;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.CompletionInfo;
import android.view.inputmethod.CorrectionInfo;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.ExtractedText;
import android.view.inputmethod.ExtractedTextRequest;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputContentInfo;
import android.view.inputmethod.InputMethodManager;

/**
 * The soft keyboard's editor: a real Editable holding a copy of the focused text field, so that
 * composing (Telex, VNI), autocorrect and swipe typing work. After each change the whole text
 * and selection go to Rust (crates/zalor-ui/src/platform/ime_bridge.rs), which applies the difference.
 */
final class ImeView extends View {
    private static final int KEY_ENTER = 0;
    private static final int KEY_BACKSPACE = 1;
    private static final int KEY_DELETE = 2;

    // keyboard::Kind in Rust.
    private static final int KIND_MESSAGE = 1;
    private static final int KIND_SEARCH = 2;
    private static final int KIND_CODE = 3;
    private static final int KIND_NUMBER = 4;
    private static final int KIND_PHONE = 5;
    private static final int KIND_DATE = 6;
    private static final int KIND_TIME = 7;

    private static native void nativeState(int epoch, String text, int start, int end);

    private static native void nativeKey(int epoch, int key);

    /** Where the keyboard's reports go: the main window's, unless a surface takes them. */
    interface Sink {
        void state(int epoch, String text, int start, int end);

        void key(int epoch, int key);
    }

    Sink sink = new Sink() {
        @Override
        public void state(int at, String text, int start, int end) {
            nativeState(at, text, start, end);
        }

        @Override
        public void key(int at, int key) {
            nativeKey(at, key);
        }
    };

    private final Editable editable = Editable.Factory.getInstance().newEditable("");
    private final InputMethodManager imm;
    private int epoch;
    private boolean password;
    private int kind;
    private Connection connection;

    private final FileActions files;

    ImeView(Context context, FileActions files) {
        super(context);
        this.files = files;
        imm = context.getSystemService(InputMethodManager.class);
        setFocusable(true);
        setFocusableInTouchMode(true);
    }

    private static native void nativeModifiers(boolean ctrl, boolean shift, boolean alt);

    /** Ahead of the native input queue, which does not say which modifiers are held. */
    @Override
    public boolean onKeyPreIme(int keyCode, KeyEvent event) {
        boolean down = event.getAction() == KeyEvent.ACTION_DOWN;
        boolean ctrl = event.isCtrlPressed() || down && KeyEvent.isModifierKey(keyCode)
                && (keyCode == KeyEvent.KEYCODE_CTRL_LEFT
                        || keyCode == KeyEvent.KEYCODE_CTRL_RIGHT);
        if (files != null) {
            nativeModifiers(ctrl, event.isShiftPressed(), event.isAltPressed());
        }
        return false;
    }

    /** A key let go in another window is never reported: nothing stays held. */
    @Override
    public void onWindowFocusChanged(boolean hasWindowFocus) {
        super.onWindowFocusChanged(hasWindowFocus);
        if (!hasWindowFocus && files != null) {
            nativeModifiers(false, false, false);
        }
    }

    void start(int newEpoch, String text, int start, int end, boolean isPassword, int newKind) {
        epoch = newEpoch;
        password = isPassword;
        kind = newKind;
        connection = null;
        BaseInputConnection.removeComposingSpans(editable);
        editable.replace(0, editable.length(), text);
        Selection.setSelection(editable, start, end);
        requestFocus();
        imm.restartInput(this);
        show();
    }

    void select(int newEpoch, int start, int end) {
        epoch = newEpoch;
        BaseInputConnection.removeComposingSpans(editable);
        Selection.setSelection(editable, start, end);
        updateSelection();
    }

    /** A screen reader moved the caret or selected: the field follows as from a keyboard. */
    boolean selectFromReader(int start, int end) {
        int length = editable.length();
        if (connection == null || start < 0 || end < 0 || start > length || end > length) {
            return false;
        }
        connection.setSelection(start, end);
        return true;
    }

    void show() {
        requestFocus();
        imm.showSoftInput(this, 0);
    }

    /**
     * A stylus began to write over the field typed in: Android's handwriting takes its strokes
     * and types through this view's connection, where the keyboard in use can do that.
     */
    void handwrite() {
        if (Build.VERSION.SDK_INT >= 34 && !password && connection != null) {
            imm.startStylusHandwriting(this);
        }
    }

    void stop() {
        connection = null;
        editable.clear();
        imm.hideSoftInputFromWindow(getWindowToken(), 0);
    }

    @Override
    public boolean onCheckIsTextEditor() {
        return true;
    }

    @Override
    public InputConnection onCreateInputConnection(EditorInfo info) {
        info.inputType = inputType();
        info.imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI | EditorInfo.IME_FLAG_NO_FULLSCREEN;
        if (kind == KIND_MESSAGE) {
            // A Return key, not a Send action: the composer has its own send button.
            info.imeOptions |= EditorInfo.IME_FLAG_NO_ENTER_ACTION;
        } else if (kind == KIND_SEARCH) {
            info.imeOptions |= EditorInfo.IME_ACTION_SEARCH;
        }
        if (password) {
            info.imeOptions |= EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING;
        }
        info.initialSelStart = Selection.getSelectionStart(editable);
        info.initialSelEnd = Selection.getSelectionEnd(editable);
        if (!password && files != null) {
            // Pictures, GIFs and stickers from the keyboard, its clipboard and its screenshot
            // suggestions. The last is what WhatsApp-style sticker keyboards offer.
            info.contentMimeTypes = new String[] {
                    "image/*", "image/gif", "image/png", "image/webp", "image/webp.wasticker"};
        }
        if (Build.VERSION.SDK_INT >= 35) {
            // Tells the keyboard that a stylus may write here (ImeView.handwrite).
            info.setStylusHandwritingEnabled(!password);
        }
        connection = new Connection();
        return connection;
    }

    private int inputType() {
        if (password) {
            return kind == KIND_NUMBER
                    ? InputType.TYPE_CLASS_NUMBER | InputType.TYPE_NUMBER_VARIATION_PASSWORD
                    : InputType.TYPE_CLASS_TEXT
                            | InputType.TYPE_TEXT_VARIATION_PASSWORD
                            | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS;
        }
        switch (kind) {
            case KIND_SEARCH:
                return InputType.TYPE_CLASS_TEXT;
            case KIND_CODE:
                return InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS;
            case KIND_NUMBER:
                return InputType.TYPE_CLASS_NUMBER;
            case KIND_PHONE:
                return InputType.TYPE_CLASS_PHONE;
            case KIND_DATE:
                return InputType.TYPE_CLASS_DATETIME | InputType.TYPE_DATETIME_VARIATION_DATE;
            case KIND_TIME:
                return InputType.TYPE_CLASS_DATETIME | InputType.TYPE_DATETIME_VARIATION_TIME;
            default:
                return InputType.TYPE_CLASS_TEXT
                        | InputType.TYPE_TEXT_FLAG_AUTO_CORRECT
                        | InputType.TYPE_TEXT_FLAG_CAP_SENTENCES
                        | InputType.TYPE_TEXT_FLAG_MULTI_LINE;
        }
    }

    private void updateSelection() {
        imm.updateSelection(
                this,
                Selection.getSelectionStart(editable),
                Selection.getSelectionEnd(editable),
                BaseInputConnection.getComposingSpanStart(editable),
                BaseInputConnection.getComposingSpanEnd(editable));
    }

    /**
     * BaseInputConnection does the editing on the Editable; this reports the result once the
     * outermost batch ends, and takes over the keys.
     */
    private final class Connection extends BaseInputConnection {
        private int batch;

        Connection() {
            super(ImeView.this, true);
        }

        @Override
        public Editable getEditable() {
            return editable;
        }

        // A connection the keyboard was restarted away from must not touch the new text.
        private boolean stale() {
            return connection != this;
        }

        private boolean changed(boolean result) {
            if (batch == 0 && !stale()) {
                report();
            }
            return result;
        }

        private void report() {
            updateSelection();
            sink.state(
                    epoch,
                    editable.toString(),
                    Math.max(0, Selection.getSelectionStart(editable)),
                    Math.max(0, Selection.getSelectionEnd(editable)));
        }

        // The soft keyboard's Return: a new line in the message composer, the Enter key (which
        // submits) elsewhere. A hardware keyboard's Enter does not come this way.
        private boolean enter() {
            finishComposingText();
            if (kind == KIND_MESSAGE) {
                return changed(super.commitText("\n", 1));
            }
            key(KEY_ENTER);
            return true;
        }

        // A key must not overtake the edits made before it: inside a batch they have not been
        // reported yet, and Enter would send the message without them.
        private void key(int key) {
            report();
            sink.key(epoch, key);
        }

        @Override
        public boolean beginBatchEdit() {
            batch++;
            return true;
        }

        @Override
        public boolean endBatchEdit() {
            if (batch > 0 && --batch == 0) {
                changed(true);
            }
            return batch > 0;
        }

        @Override
        public boolean commitText(CharSequence text, int newCursorPosition) {
            if (stale()) {
                return false;
            }
            // Return arrives as a committed newline.
            if ("\n".contentEquals(text)) {
                return enter();
            }
            return changed(super.commitText(text, newCursorPosition));
        }

        @Override
        public boolean setComposingText(CharSequence text, int newCursorPosition) {
            return !stale() && changed(super.setComposingText(text, newCursorPosition));
        }

        @Override
        public boolean setComposingRegion(int start, int end) {
            return !stale() && changed(super.setComposingRegion(start, end));
        }

        @Override
        public boolean finishComposingText() {
            return !stale() && changed(super.finishComposingText());
        }

        @Override
        public boolean setSelection(int start, int end) {
            return !stale() && changed(super.setSelection(start, end));
        }

        @Override
        public boolean commitCompletion(CompletionInfo text) {
            return text.getText() != null && commitText(text.getText(), 1);
        }

        @Override
        public boolean commitCorrection(CorrectionInfo info) {
            // The new text comes by itself, through setComposingText or commitText.
            return !stale();
        }

        @Override
        public boolean deleteSurroundingText(int before, int after) {
            if (stale()) {
                return false;
            }
            // Nothing left of the cursor here, but the field may hold more (passwords).
            if (before > 0 && Selection.getSelectionStart(editable) == 0
                    && Selection.getSelectionEnd(editable) == 0) {
                key(KEY_BACKSPACE);
                return true;
            }
            return changed(super.deleteSurroundingText(before, after));
        }

        @Override
        public boolean deleteSurroundingTextInCodePoints(int before, int after) {
            if (stale()) {
                return false;
            }
            if (before > 0 && Selection.getSelectionStart(editable) == 0
                    && Selection.getSelectionEnd(editable) == 0) {
                key(KEY_BACKSPACE);
                return true;
            }
            return changed(super.deleteSurroundingTextInCodePoints(before, after));
        }

        @Override
        public ExtractedText getExtractedText(ExtractedTextRequest request, int flags) {
            ExtractedText out = new ExtractedText();
            out.text = editable.toString();
            out.selectionStart = Selection.getSelectionStart(editable);
            out.selectionEnd = Selection.getSelectionEnd(editable);
            out.partialStartOffset = -1;
            return out;
        }

        @Override
        public boolean commitContent(InputContentInfo content, int flags, Bundle options) {
            if (stale() || password || files == null) {
                return false;
            }
            boolean granted = (flags & INPUT_CONTENT_GRANT_READ_URI_PERMISSION) != 0;
            if (granted) {
                try {
                    content.requestPermission();
                } catch (RuntimeException e) {
                    return false;
                }
            }
            // The callback holds `content`: the grant may end when it is collected.
            files.insert(content.getContentUri(), () -> {
                if (granted) {
                    content.releasePermission();
                }
            });
            return true;
        }

        // The keyboard's copy, cut and paste buttons.
        @Override
        public boolean performContextMenuAction(int id) {
            if (stale()) {
                return false;
            }
            ClipboardManager clipboard = getContext().getSystemService(ClipboardManager.class);
            int start = Math.max(0, Selection.getSelectionStart(editable));
            int end = Math.max(0, Selection.getSelectionEnd(editable));
            if (id == android.R.id.paste || id == android.R.id.pasteAsPlainText) {
                ClipData clip = clipboard.getPrimaryClip();
                if (clip == null || clip.getItemCount() == 0) {
                    return true;
                }
                // A password field takes text only. A surface takes text only too: files go
                // to the main window.
                if (!password && files != null && clip.getItemAt(0).getText() == null
                        && files.paste(clip)) {
                    return true;
                }
                CharSequence text = clip.getItemAt(0).getText();
                // A picture or file pasted into a surface has nowhere to go: say so.
                if (text == null && files == null) {
                    Toast.makeText(getContext(), R.string.paste_in_app, Toast.LENGTH_LONG).show();
                }
                return text == null || changed(super.commitText(text.toString(), 1));
            }
            if (id == android.R.id.selectAll) {
                Selection.selectAll(editable);
                return changed(true);
            }
            if ((id == android.R.id.copy || id == android.R.id.cut) && !password && start != end) {
                int from = Math.min(start, end);
                int to = Math.max(start, end);
                clipboard.setPrimaryClip(FileActions.sensitive(ClipData.newPlainText(
                        "zalor", editable.subSequence(from, to).toString())));
                if (id == android.R.id.cut) {
                    editable.delete(from, to);
                    changed(true);
                }
                return true;
            }
            return false;
        }

        @Override
        public boolean performEditorAction(int action) {
            if (stale()) {
                return false;
            }
            return enter();
        }

        // Keys would otherwise go to the activity's input queue, past the Editable.
        @Override
        public boolean sendKeyEvent(KeyEvent event) {
            if (stale() || event.getAction() != KeyEvent.ACTION_DOWN) {
                return !stale();
            }
            int start = Math.max(0, Selection.getSelectionStart(editable));
            int end = Math.max(0, Selection.getSelectionEnd(editable));
            int from = Math.min(start, end);
            int to = Math.max(start, end);
            switch (event.getKeyCode()) {
                case KeyEvent.KEYCODE_ENTER:
                case KeyEvent.KEYCODE_NUMPAD_ENTER:
                    return enter();
                case KeyEvent.KEYCODE_DEL:
                    if (from == to) {
                        if (from == 0) {
                            key(KEY_BACKSPACE);
                            return true;
                        }
                        from = Character.offsetByCodePoints(editable, from, -1);
                    }
                    editable.delete(from, to);
                    return changed(true);
                case KeyEvent.KEYCODE_FORWARD_DEL:
                    if (from == to) {
                        if (to == editable.length()) {
                            key(KEY_DELETE);
                            return true;
                        }
                        to = Character.offsetByCodePoints(editable, to, 1);
                    }
                    editable.delete(from, to);
                    return changed(true);
                case KeyEvent.KEYCODE_DPAD_LEFT:
                    if (from > 0) {
                        Selection.setSelection(editable,
                                Character.offsetByCodePoints(editable, from, -1));
                    }
                    return changed(true);
                case KeyEvent.KEYCODE_DPAD_RIGHT:
                    if (to < editable.length()) {
                        Selection.setSelection(editable,
                                Character.offsetByCodePoints(editable, to, 1));
                    }
                    return changed(true);
                default:
                    int c = event.getUnicodeChar();
                    return c == 0 || commitText(new String(Character.toChars(c)), 1);
            }
        }
    }
}
