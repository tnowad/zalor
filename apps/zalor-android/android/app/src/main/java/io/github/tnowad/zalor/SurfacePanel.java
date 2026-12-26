package io.github.tnowad.zalor;

import android.content.Context;
import android.util.Log;
import android.view.View;

/** The chat of a head, drawn by the surface host (ZalorSurfaceView). */
final class SurfacePanel implements HeadPanel {
    private static final String TAG = "zalor-heads";

    private ZalorSurfaceView chat;

    @Override
    public View open(Context context, String account, String conv, Listener listener) {
        try {
            ZalorSurfaceView view =
                    new ZalorSurfaceView(context, account, conv, new ZalorSurfaceView.Listener() {
                        @Override
                        public void shown() {
                            listener.shown();
                        }

                        @Override
                        public void closed() {
                            listener.closed();
                        }

                        @Override
                        public void failed() {
                            listener.failed();
                        }

                        @Override
                        public void backChanged(boolean can) {
                            listener.backChanged(can);
                        }

                        @Override
                        public void openedApp() {
                            listener.openedApp();
                        }
                    });
            if (!view.opened()) {
                return null;
            }
            chat = view;
            return view;
        } catch (RuntimeException | UnsatisfiedLinkError e) {
            Log.w(TAG, "no chat surface: " + e.getClass().getSimpleName());
            return null;
        }
    }

    @Override
    public void front(boolean focused) {
        if (chat != null) {
            chat.front(focused);
        }
    }

    @Override
    public boolean back() {
        return chat != null && chat.back();
    }

    @Override
    public void trim() {
        if (chat != null) {
            chat.trim();
        }
    }

    @Override
    public void close() {
        if (chat != null) {
            chat.release();
            chat = null;
        }
    }
}
