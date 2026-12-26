package io.github.tnowad.zalor;

import java.io.File;
import java.io.IOException;
import java.nio.file.Files;

/** What the document provider lists and opens (run.sh). */
public final class DocumentIndexTest {
    private static final String A = "0123456789abcdef0123456789abcdef";
    private static final String B = "fedcba9876543210fedcba9876543210";

    public static void main(String[] args) throws IOException {
        ids();
        folders();
        files();
        age();
        System.out.println("DocumentIndex: ok");
    }

    private static String line(String id, String day, String path) {
        return id + "\t" + day + "\t5\t3\ttext/plain\ta.txt\t" + path + "\n";
    }

    private static DocumentIndex two() {
        return DocumentIndex.parse("zalor-documents 1\n" + line(A, "2026-12-01", "/x/a")
                + line(B, "2026-12-02", "/x/b"));
    }

    private static void ids() {
        DocumentIndex index = two();
        assert index.file(A).path.equals("/x/a");
        // A path, a traversal, a guess or a part of an id finds nothing.
        for (String forged : new String[] {"/x/a", "../a", A + "/..", A.substring(1),
                A.toUpperCase(), "", "root", "day:2026-12-01"}) {
            assert index.file(forged) == null : forged;
        }
        assert index.day("day:2026-12-03") == null;
        assert index.day("day:../..") == null;
        assert index.day(A) == null;
        // Not an index, or a damaged line: nothing.
        assert DocumentIndex.parse("").days().isEmpty();
        assert DocumentIndex.parse(line(A, "2026-12-01", "/x/a")).days().isEmpty();
        assert DocumentIndex.parse("zalor-documents 1\n" + line("../x", "2026-12-01", "/x/a")
                + line(A, "soon", "/x/a") + "short\n").days().isEmpty();
    }

    private static void folders() {
        DocumentIndex index = two();
        assert index.days().toString().equals("[2026-12-02, 2026-12-01]");
        assert index.filesOf("2026-12-01").size() == 1;
        assert index.isChild("root", A);
        assert index.isChild("root", "day:2026-12-02");
        assert index.isChild("day:2026-12-01", A);
        assert !index.isChild("day:2026-12-02", A);
        assert !index.isChild(A, B);
        assert !index.isChild("root", "/etc/passwd");
    }

    private static void files() throws IOException {
        File root = Files.createTempDirectory("zalor-documents").toFile();
        File files = new File(root, "files");
        File downloads = new File(files, "media/me/ZaloDownloads");
        assert downloads.mkdirs();
        File good = write(new File(downloads, "a.txt"));
        File session = write(new File(files, "session.json"));
        File outsideDir = new File(root, "ZaloDownloads");
        assert outsideDir.mkdirs();
        File outside = write(new File(outsideDir, "o.txt"));
        File link = new File(downloads, "link.txt");
        Files.createSymbolicLink(link.toPath(), session.toPath());

        assert confined(files, good) != null;
        assert confined(files, session) == null : "not a download";
        assert confined(files, outside) == null : "outside the app";
        assert confined(files, link) == null : "a link out of the folder";
        assert confined(files, new File(downloads, "../../../session.json")) == null;
        assert confined(files, new File(downloads, "gone.txt")) == null;
        assert confined(files, downloads) == null : "a folder";
    }

    private static void age() {
        long now = 1_800_000_000_000L;
        long day = 24 * 60 * 60 * 1000L;
        assert DocumentIndex.fresh(now, now);
        assert DocumentIndex.fresh(now - day, now);
        assert !DocumentIndex.fresh(now - day - 1, now) : "left by a dead process";
        assert !DocumentIndex.fresh(now + day + 1, now) : "a clock set back";
        assert !DocumentIndex.fresh(0, now);
    }

    private static File write(File file) throws IOException {
        Files.write(file.toPath(), new byte[] {1});
        return file;
    }

    private static File confined(File files, File path) {
        DocumentIndex.Entry entry = DocumentIndex.parse("zalor-documents 1\n"
                + line(A, "2026-12-01", path.getPath())).file(A);
        return DocumentIndex.confined(files, entry);
    }
}
