package io.github.tnowad.zalor;

import android.content.Context;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.nio.charset.StandardCharsets;

/** Spike S3/S4: the journal, one "millis TAB pid TAB text" line each (src/spike.rs writes too). */
final class SpikeLog {
    static File file(Context context) {
        return new File(context.getFilesDir(), "spike.log");
    }

    static synchronized void add(Context context, String text) {
        String line = System.currentTimeMillis() + "\t" + android.os.Process.myPid() + "\t" + text
                + "\n";
        try (FileOutputStream out = new FileOutputStream(file(context), true)) {
            out.write(line.getBytes(StandardCharsets.UTF_8));
        } catch (IOException e) {
            // A lost line shows as a gap.
        }
    }

    private SpikeLog() {}
}
