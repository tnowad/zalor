package io.github.tnowad.zalor;

/**
 * What the removal of one of zalor's tasks means to a service. Android tells every started
 * service of each removed task: of a chat window, a bubble or a picker's trampoline too, also
 * where zalor itself removed it.
 */
final class TaskRules {
    private TaskRules() {
    }

    /**
     * Whether the removed task is the main window's, the one whose swiping away is the user
     * leaving zalor. {@code root} is the class the task was started on, null where not known.
     */
    static boolean mainWindow(String root, String main) {
        return main.equals(root);
    }
}
