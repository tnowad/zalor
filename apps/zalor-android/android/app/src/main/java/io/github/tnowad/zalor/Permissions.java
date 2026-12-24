package io.github.tnowad.zalor;

import android.app.Activity;
import android.app.Fragment;
import android.app.FragmentManager;
import android.content.Context;
import android.content.pm.PackageManager;
import android.os.Handler;
import android.os.Looper;

import java.util.ArrayList;
import java.util.HashSet;
import java.util.List;
import java.util.Set;
import java.util.function.Consumer;

/**
 * Runtime permissions, asked for when a feature is first used. The answer comes back through a
 * fragment with no view, so the activity needs no code for it. Android shows one request at a
 * time, so the others wait here.
 *
 * <p>The framework fragment is deprecated in favour of the androidx one, whose library this app
 * does not pack.
 */
@SuppressWarnings("deprecation")
final class Permissions {
    private static final String TAG = "zalor-permissions";

    private static final class Ask {
        final Activity activity;
        final String permission;
        final Consumer<Boolean> done;

        Ask(Activity activity, String permission, Consumer<Boolean> done) {
            this.activity = activity;
            this.permission = permission;
            this.done = done;
        }
    }

    private static final Handler MAIN = new Handler(Looper.getMainLooper());
    /** Waiting requests, the one on screen first. Main thread only. */
    private static final List<Ask> QUEUE = new ArrayList<>();
    /** Refused since the app started. */
    private static final Set<String> REFUSED = new HashSet<>();

    static boolean granted(Activity activity, String permission) {
        return activity.checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED;
    }

    /**
     * Refused, and Android will not show the question again.
     *
     * <p>Android has no call for this. Its rationale flag is false before the first refusal, stays
     * as it was when the question is dismissed, is true after a refusal, and false again once
     * refused for good. So "false" only means "for good" if it has been true before, which is
     * remembered across starts.
     */
    static synchronized boolean blocked(Activity activity, String permission) {
        return REFUSED.contains(permission)
                && !activity.shouldShowRequestPermissionRationale(permission)
                && preferences(activity).getBoolean(permission, false);
    }

    private static android.content.SharedPreferences preferences(Context context) {
        return context.getSharedPreferences("permissions", Context.MODE_PRIVATE);
    }

    private static void noteRationale(Activity activity, String permission) {
        if (activity.shouldShowRequestPermissionRationale(permission)) {
            preferences(activity).edit().putBoolean(permission, true).apply();
        }
    }

    /** Calls {@code done} on the main thread with whether the permission is now held. */
    static void request(Activity activity, String permission, Consumer<Boolean> done) {
        MAIN.post(() -> {
            boolean held = granted(activity, permission);
            // A closing activity cannot ask.
            if (held || activity.isFinishing() || activity.isDestroyed()) {
                done.accept(held);
                return;
            }
            // Before asking: a refusal for good takes the flag away.
            noteRationale(activity, permission);
            QUEUE.add(new Ask(activity, permission, done));
            if (QUEUE.size() == 1) {
                show();
            }
        });
    }

    /** A question is on screen or waiting. Main thread only. */
    static boolean asking() {
        return !QUEUE.isEmpty();
    }

    private static void show() {
        Ask ask = QUEUE.get(0);
        FragmentManager manager = ask.activity.getFragmentManager();
        Fragment fragment = manager.findFragmentByTag(TAG);
        if (fragment == null) {
            fragment = new AskFragment();
            manager.beginTransaction().add(fragment, TAG).commitAllowingStateLoss();
            manager.executePendingTransactions();
        }
        fragment.requestPermissions(new String[] {ask.permission}, 1);
    }

    private static void answered(int[] results) {
        if (QUEUE.isEmpty()) {
            return;
        }
        Ask first = QUEUE.get(0);
        boolean ok = granted(first.activity, first.permission);
        noteRationale(first.activity, first.permission);
        // No results: the request was cancelled, which says nothing about the user's wish.
        if (!ok && results.length > 0) {
            synchronized (Permissions.class) {
                REFUSED.add(first.permission);
            }
        }
        for (int i = QUEUE.size() - 1; i >= 0; i--) {
            if (QUEUE.get(i).permission.equals(first.permission)) {
                QUEUE.remove(i).done.accept(ok);
            }
        }
        if (!QUEUE.isEmpty()) {
            show();
        }
    }

    public static final class AskFragment extends Fragment {
        @Override
        public void onRequestPermissionsResult(int code, String[] permissions, int[] results) {
            answered(results);
        }
    }

    private Permissions() {}
}
