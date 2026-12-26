package io.github.tnowad.zalor.probe;

/** S8: which notification can be answered from the car. */
public final class MessageProbeActivity extends Screen {
    @Override
    void build() {
        text("Connect the Desktop Head Unit first (SPIKE.md): the car only shows messages posted "
                + "while it is connected. Lock the phone, reply from the head unit, then read "
                + "the log.");
        for (int variant = 0; variant < Messages.NAMES.length; variant++) {
            int v = variant;
            button("Post " + Messages.NAMES[v], () -> Messages.post(this, v, true));
            button("Post " + Messages.NAMES[v] + " in 8 s", () -> {
                android.content.Context app = getApplicationContext();
                P.MAIN.postDelayed(() -> Messages.post(app, v, true), 8000);
            });
        }
    }
}
