package io.github.tnowad.zalor;

/**
 * The tags of the notifications that are about a chat. Each one that names a chat is posted with
 * a tag: the chat itself, or {@link #of} for another kind. Hiding a chat takes down every
 * notification whose tag is {@link #about} it, so a new kind needs no other change. No Android
 * in it (jvm-tests).
 */
final class ChatTags {
    /** Not in a chat's id. */
    private static final char OF = '|';

    private ChatTags() {}

    static String of(String kind, String conv) {
        return kind + OF + conv;
    }

    static boolean about(String tag, String conv) {
        return tag != null && (tag.equals(conv) || tag.endsWith(OF + conv));
    }
}
