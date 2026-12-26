package io.github.tnowad.zalor;

import java.io.File;
import java.io.IOException;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.TreeSet;

/**
 * What {@link ZalorDocuments} may list: the index Rust writes (shell/phone/documents.rs), and
 * the checks on it. A document is found by its whole id and nothing is made of an id: a path or
 * a forged one finds nothing. No Android classes (jvm-tests).
 */
final class DocumentIndex {
    static final String ROOT = "root";
    private static final String DAY = "day:";
    private static final String HEADER = "zalor-documents 1";
    private static final String DOWNLOADS = "ZaloDownloads";
    /**
     * How long an index is offered after zalor last wrote or confirmed it. What was recalled or
     * deleted elsewhere while the process was dead is unknown to it: the list does not outlive
     * that for more than this.
     */
    static final long FRESH_MS = 24 * 60 * 60 * 1000L;

    static final class Entry {
        final String id;
        final String day;
        final long millis;
        final long size;
        final String mime;
        final String name;
        final String path;

        private Entry(String[] fields) {
            id = fields[0];
            day = fields[1];
            millis = Long.parseLong(fields[2]);
            size = Long.parseLong(fields[3]);
            mime = fields[4];
            name = fields[5];
            path = fields[6];
        }
    }

    private final Map<String, Entry> entries = new LinkedHashMap<>();

    /** A time of writing far ahead of the clock is not trusted either. */
    static boolean fresh(long written, long now) {
        return Math.abs(now - written) <= FRESH_MS;
    }

    /** Empty for anything that is not an index. */
    static DocumentIndex parse(String text) {
        DocumentIndex index = new DocumentIndex();
        String[] lines = text.split("\n");
        if (lines.length == 0 || !HEADER.equals(lines[0])) {
            return index;
        }
        for (int i = 1; i < lines.length; i++) {
            String[] fields = lines[i].split("\t", -1);
            if (fields.length != 7 || !fields[0].matches("[0-9a-f]{32}")
                    || !fields[1].matches("\\d{4}-\\d{2}-\\d{2}")) {
                continue;
            }
            try {
                index.entries.put(fields[0], new Entry(fields));
            } catch (NumberFormatException e) {
                // A damaged line offers nothing.
            }
        }
        return index;
    }

    Entry file(String id) {
        return entries.get(id);
    }

    /** The days that have files, the latest first. */
    List<String> days() {
        TreeSet<String> days = new TreeSet<>();
        for (Entry entry : entries.values()) {
            days.add(entry.day);
        }
        return new ArrayList<>(days.descendingSet());
    }

    static String dayId(String day) {
        return DAY + day;
    }

    /** The day a folder's id stands for, if it has files; else null. */
    String day(String id) {
        if (!id.startsWith(DAY)) {
            return null;
        }
        String day = id.substring(DAY.length());
        return days().contains(day) ? day : null;
    }

    List<Entry> filesOf(String day) {
        List<Entry> files = new ArrayList<>();
        for (Entry entry : entries.values()) {
            if (entry.day.equals(day)) {
                files.add(entry);
            }
        }
        return files;
    }

    /** Whether {@code child} lies under the folder {@code parent}. */
    boolean isChild(String parent, String child) {
        Entry entry = entries.get(child);
        if (ROOT.equals(parent)) {
            return entry != null || day(child) != null;
        }
        String day = day(parent);
        return day != null && entry != null && entry.day.equals(day);
    }

    /**
     * The file of {@code entry}, if it is really one of zalor's downloads: inside the app's
     * private files, in a folder of downloads, once every link is followed. A tampered index
     * cannot offer the session.
     */
    static File confined(File files, Entry entry) {
        try {
            File real = new File(entry.path).getCanonicalFile();
            String base = files.getCanonicalPath() + File.separator;
            if (!real.getPath().startsWith(base) || !real.isFile()) {
                return null;
            }
            for (File dir = real.getParentFile(); dir != null; dir = dir.getParentFile()) {
                if (DOWNLOADS.equals(dir.getName())) {
                    return real;
                }
            }
            return null;
        } catch (IOException e) {
            return null;
        }
    }
}
