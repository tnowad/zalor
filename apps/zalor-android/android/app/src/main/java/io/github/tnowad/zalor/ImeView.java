package io.github.tnowad.zalor;

import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.net.Uri;
import android.os.Bundle;
import android.text.Editable;
import android.text.InputType;
import android.text.Selection;
import android.view.KeyEvent;
import android.view.View;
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
 * and selection go to Rust (crates/zalor-ui/src/ime_bridge.rs), which applies the difference.
 */
final class ImeView extends View {
    private static final int KEY_ENTER = 0;
    private static final int KEY_BACKSPACE = 1;
    private static final int KEY_DELETE = 2;

    private static native void nativeState(int epoch, String text, int start, int end);

    private static native void nativeKey(int epoch, int key);

    private final Editable editable = Editable.Factory.getInstance().newEditable("");
    private final InputMethodManager imm;
    private int epoch;
    private boolean password;
    private Connection connection;

    private final FileActions files;

    ImeView(Context context, FileActions files) {
        super(context);
        this.files = files;
        imm = context.getSystemService(InputMethodManager.class);
        setFocusable(true);
        setFocusableInTouchMode(true);
    }

    void start(int newEpoch, String text, int start, int end, boolean isPassword) {
        epoch = newEpoch;
        password = isPassword;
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

    void show() {
        requestFocus();
        imm.showSoftInput(this, 0);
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
        info.inputType = InputType.TYPE_CLASS_TEXT
                | (password
                        ? InputType.TYPE_TEXT_VARIATION_PASSWORD
                        : InputType.TYPE_TEXT_FLAG_AUTO_CORRECT
                                | InputType.TYPE_TEXT_FLAG_CAP_SENTENCES
                                | InputType.TYPE_TEXT_FLAG_MULTI_LINE);
        info.imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI | EditorInfo.IME_FLAG_NO_FULLSCREEN;
        info.initialSelStart = Selection.getSelectionStart(editable);
        info.initialSelEnd = Selection.getSelectionEnd(editable);
        if (!password) {
            // Pictures from the keyboard (its clipboard and screenshot suggestions).
            info.contentMimeTypes = new String[] {"image/*"};
        }
        connection = new Connection();
        return connection;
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
                updateSelection();
                nativeState(
                        epoch,
                        editable.toString(),
                        Math.max(0, Selection.getSelectionStart(editable)),
                        Math.max(0, Selection.getSelectionEnd(editable)));
            }
            return result;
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
            // Enter arrives as a committed newline; the app decides whether it sends.
            if ("\n".contentEquals(text)) {
                finishComposingText();
                nativeKey(epoch, KEY_ENTER);
                return true;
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
                nativeKey(epoch, KEY_BACKSPACE);
                return true;
            }
            return changed(super.deleteSurroundingText(before, after));
        }

        @Override
        public boolean deleteSurroundingTextInCodePoints(int before, int after) {
            return !stale() && changed(super.deleteSurroundingTextInCodePoints(before, after));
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
            if (stale() || password) {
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
            files.pasteImage(content.getContentUri(), () -> {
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
                Uri uri = clip.getItemAt(0).getUri();
                if (uri != null && clip.getDescription().hasMimeType("image/*")) {
                    files.pasteImage(uri, () -> { });
                    return true;
                }
                CharSequence text = clip.getItemAt(0).getText();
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
            finishComposingText();
            nativeKey(epoch, KEY_ENTER);
            return true;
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
                    finishComposingText();
                    nativeKey(epoch, KEY_ENTER);
                    return true;
                case KeyEvent.KEYCODE_DEL:
                    if (from == to) {
                        if (from == 0) {
                            nativeKey(epoch, KEY_BACKSPACE);
                            return true;
                        }
                        from = Character.offsetByCodePoints(editable, from, -1);
                    }
                    editable.delete(from, to);
                    return changed(true);
                case KeyEvent.KEYCODE_FORWARD_DEL:
                    if (from == to) {
                        if (to == editable.length()) {
                            nativeKey(epoch, KEY_DELETE);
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
