package io.github.tnowad.zalor;

public final class ChatTagsTest {
    public static void main(String[] args) {
        assert ChatTags.about("u:1", "u:1");
        assert ChatTags.about(ChatTags.of("missed", "u:1"), "u:1");
        assert !ChatTags.about("u:12", "u:1");
        assert !ChatTags.about(ChatTags.of("missed", "u:12"), "u:1");
        assert !ChatTags.about("u:1", "1");
        assert !ChatTags.about("missed", "u:1");
        assert !ChatTags.about(null, "u:1");
        System.out.println("ChatTags: ok");
    }
}
