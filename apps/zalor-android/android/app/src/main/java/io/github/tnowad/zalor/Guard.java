package io.github.tnowad.zalor;

import android.app.Activity;
import android.content.Context;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.hardware.biometrics.BiometricManager;
import android.hardware.biometrics.BiometricPrompt;
import android.hardware.fingerprint.FingerprintManager;
import android.os.Build;
import android.os.CancellationSignal;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyPermanentlyInvalidatedException;
import android.security.keystore.KeyProperties;
import android.util.Base64;
import android.view.WindowManager;

import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.security.KeyStore;
import java.security.MessageDigest;
import java.security.SecureRandom;

import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;

/**
 * The phone's side of the app lock (apps/zalor-android/src/guard.rs): unlocking with a strong
 * biometric, the window kept out of screenshots and the recent apps, and whether notifications
 * show on the lock screen.
 *
 * <p>A passed prompt counts only if it opened what was sealed when unlocking was turned on, under
 * a Keystore key that needs the biometric for each use and that a newly enrolled finger or face
 * invalidates.
 */
public final class Guard {
    // Codes shared with guard.rs.
    private static final int UNAVAILABLE = 0;
    private static final int OFF = 1;
    private static final int ON = 2;
    private static final int CHANGED = 3;

    private static final String PREFERENCES = "guard";
    private static final String PROVIDER = "AndroidKeyStore";
    private static final String CIPHER = "AES/GCM/NoPadding";

    private static native void nativeUnlocked(long ticket);

    private static native void nativeChanged();

    private final Activity activity;
    private boolean prompting;

    Guard(Activity activity) {
        this.activity = activity;
        applyScreen();
    }

    private static SharedPreferences preferences(Context context) {
        return context.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE);
    }

    private SharedPreferences preferences() {
        return preferences(activity);
    }

    /** Whether a message notification may show on the lock screen. */
    static boolean onLockScreen(Context context) {
        SharedPreferences p = preferences(context);
        return !p.getBoolean("passcode", false) && p.getBoolean("lock_screen", true);
    }

    /** Whether the signed-in account has an app passcode. */
    static boolean locks(Context context) {
        return preferences(context).getBoolean("passcode", false);
    }

    // ---- The window ----

    public boolean hidesScreen() {
        return preferences().getBoolean("secure", true);
    }

    public void setHidesScreen(boolean on) {
        preferences().edit().putBoolean("secure", on).apply();
        applyScreen();
    }

    public void passcodeSet(boolean set) {
        preferences().edit().putBoolean("passcode", set).apply();
        applyScreen();
        if (set) {
            // An open bubble would go on showing the chat without the passcode.
            BubbleActivity.closeAll();
            // And no chat's name stays in a notification or in the system's settings for them.
            Notify notify = Notify.get();
            if (notify != null) {
                notify.forgetChats();
            }
        }
    }

    public boolean lockScreenShown() {
        return preferences().getBoolean("lock_screen", true);
    }

    public void setLockScreenShown(boolean on) {
        preferences().edit().putBoolean("lock_screen", on).apply();
    }

    private void applyScreen() {
        activity.runOnUiThread(() -> protect(activity));
        ChatWindowActivity.protectAll();
    }

    /** Keeps a window out of screenshots and recents, as the settings and passcode say. */
    static void protect(Activity activity) {
        boolean hide = preferences(activity).getBoolean("secure", true)
                && preferences(activity).getBoolean("passcode", false);
        if (hide) {
            activity.getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        } else {
            activity.getWindow().clearFlags(WindowManager.LayoutParams.FLAG_SECURE);
        }
        if (Build.VERSION.SDK_INT >= 33) {
            activity.setRecentsScreenshotEnabled(!hide);
        }
    }

    // ---- Biometrics ----

    @SuppressWarnings("deprecation")
    private boolean enrolled() {
        if (Build.VERSION.SDK_INT >= 30) {
            return activity.getSystemService(BiometricManager.class)
                    .canAuthenticate(BiometricManager.Authenticators.BIOMETRIC_STRONG)
                    == BiometricManager.BIOMETRIC_SUCCESS;
        }
        if (Build.VERSION.SDK_INT >= 29) {
            return activity.getSystemService(BiometricManager.class).canAuthenticate()
                    == BiometricManager.BIOMETRIC_SUCCESS;
        }
        // Android 9 has the prompt but nothing to ask what is enrolled, but for fingers.
        if (Build.VERSION.SDK_INT < 28
                || !activity.getPackageManager()
                        .hasSystemFeature(PackageManager.FEATURE_FINGERPRINT)) {
            return false;
        }
        FingerprintManager fingers = activity.getSystemService(FingerprintManager.class);
        return fingers != null && fingers.hasEnrolledFingerprints();
    }

    private static String id(String account) {
        try {
            byte[] hash = MessageDigest.getInstance("SHA-256")
                    .digest(account.getBytes(StandardCharsets.UTF_8));
            return Base64.encodeToString(hash, 0, 12,
                    Base64.NO_WRAP | Base64.URL_SAFE | Base64.NO_PADDING);
        } catch (GeneralSecurityException e) {
            throw new IllegalStateException(e);
        }
    }

    private static KeyStore keystore() throws GeneralSecurityException, IOException {
        KeyStore store = KeyStore.getInstance(PROVIDER);
        store.load(null);
        return store;
    }

    private static String alias(String id) {
        return "zalor.unlock.v1." + id;
    }

    private void forget(String id) {
        preferences().edit().remove("bio." + id).remove("changed." + id).apply();
        try {
            keystore().deleteEntry(alias(id));
        } catch (GeneralSecurityException | IOException e) {
            // Nothing sealed under it is kept any more.
        }
    }

    /** The cipher that opens what was sealed for {@code id}; null if it cannot be. */
    private Cipher opening(String id) {
        String sealed = preferences().getString("bio." + id, null);
        if (sealed == null) {
            return null;
        }
        try {
            byte[] iv = Base64.decode(sealed.substring(0, sealed.indexOf(':')), Base64.NO_WRAP);
            SecretKey key = (SecretKey) keystore().getKey(alias(id), null);
            if (key == null) {
                return null;
            }
            Cipher cipher = Cipher.getInstance(CIPHER);
            cipher.init(Cipher.DECRYPT_MODE, key, new GCMParameterSpec(128, iv));
            return cipher;
        } catch (KeyPermanentlyInvalidatedException e) {
            forget(id);
            preferences().edit().putBoolean("changed." + id, true).apply();
            return null;
        } catch (GeneralSecurityException | IOException | RuntimeException e) {
            return null;
        }
    }

    public int biometric(String account) {
        if (!enrolled()) {
            return UNAVAILABLE;
        }
        String id = id(account);
        if (opening(id) != null) {
            return ON;
        }
        return preferences().getBoolean("changed." + id, false) ? CHANGED : OFF;
    }

    public void setBiometric(
            String account, boolean on, String title, String cancel) {
        String id = id(account);
        forget(id);
        if (!on) {
            nativeChanged();
            return;
        }
        activity.runOnUiThread(() -> {
            try {
                KeyGenerator generator = KeyGenerator.getInstance(
                        KeyProperties.KEY_ALGORITHM_AES, PROVIDER);
                generator.init(new KeyGenParameterSpec.Builder(alias(id),
                        KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
                        .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                        .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                        .setKeySize(256)
                        // Each use needs the biometric, and a new enrolment ends the key.
                        .setUserAuthenticationRequired(true)
                        .setInvalidatedByBiometricEnrollment(true)
                        .build());
                SecretKey key = generator.generateKey();
                Cipher cipher = Cipher.getInstance(CIPHER);
                cipher.init(Cipher.ENCRYPT_MODE, key);
                prompt(cipher, title, cancel, passed -> {
                    byte[] secret = new byte[32];
                    new SecureRandom().nextBytes(secret);
                    byte[] sealed = passed.doFinal(secret);
                    preferences().edit().putString("bio." + id,
                            Base64.encodeToString(passed.getIV(), Base64.NO_WRAP) + ":"
                                    + Base64.encodeToString(sealed, Base64.NO_WRAP))
                            .apply();
                });
            } catch (GeneralSecurityException | RuntimeException e) {
                forget(id);
                nativeChanged();
            }
        });
    }

    /** False when the prompt cannot be shown now. */
    public boolean ask(String account, long ticket, String title, String cancel) {
        Notify notify = Notify.get();
        if (notify == null || !notify.resumed()) {
            return false;
        }
        String id = id(account);
        Cipher cipher = opening(id);
        if (cipher == null) {
            nativeChanged();
            return true;
        }
        activity.runOnUiThread(() -> prompt(cipher, title, cancel, passed -> {
            String sealed = preferences().getString("bio." + id, "");
            byte[] bytes = Base64.decode(sealed.substring(sealed.indexOf(':') + 1), Base64.NO_WRAP);
            // Fails unless this is the key that sealed it, used with the biometric.
            passed.doFinal(bytes);
            nativeUnlocked(ticket);
        }));
        return true;
    }

    private interface Passed {
        void use(Cipher cipher) throws GeneralSecurityException;
    }

    private void prompt(Cipher cipher, String title, String cancel, Passed passed) {
        if (Build.VERSION.SDK_INT < 28 || prompting) {
            return;
        }
        BiometricPrompt.Builder builder = new BiometricPrompt.Builder(activity)
                .setTitle(title)
                .setNegativeButton(cancel, activity.getMainExecutor(), (dialog, which) -> {
                    prompting = false;
                    nativeChanged();
                });
        if (Build.VERSION.SDK_INT >= 30) {
            builder.setAllowedAuthenticators(BiometricManager.Authenticators.BIOMETRIC_STRONG);
        }
        prompting = true;
        try {
            builder.build().authenticate(
                    new BiometricPrompt.CryptoObject(cipher),
                    new CancellationSignal(),
                    activity.getMainExecutor(),
                    new BiometricPrompt.AuthenticationCallback() {
                        @Override
                        public void onAuthenticationSucceeded(
                                BiometricPrompt.AuthenticationResult result) {
                            prompting = false;
                            try {
                                passed.use(result.getCryptoObject().getCipher());
                            } catch (GeneralSecurityException | RuntimeException e) {
                                // Not the key that sealed it: stays locked.
                            }
                            nativeChanged();
                        }

                        @Override
                        public void onAuthenticationError(int code, CharSequence message) {
                            // Cancelled or locked out by the system: the passcode remains.
                            prompting = false;
                            nativeChanged();
                        }
                    });
        } catch (RuntimeException e) {
            prompting = false;
        }
    }
}
