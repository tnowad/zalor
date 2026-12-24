package io.github.tnowad.zalor;

import android.os.Build;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyPermanentlyInvalidatedException;
import android.security.keystore.KeyProperties;

import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.security.Key;
import java.security.KeyStore;
import java.security.KeyStoreException;

import javax.crypto.AEADBadTagException;
import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;

/**
 * AES-256-GCM under a key that stays in the Android Keystore (in the TEE where the phone has
 * one; not StrongBox, which is slow and fails more often). It asks for no user authentication and
 * no unlocked screen, so that the app can read its login while the phone is locked.
 *
 * <p>Called from Rust (apps/zalor-android/src/vault.rs). Nothing is thrown across JNI: a reply
 * is one status byte, then the result or the name of what failed (crates/zalo-client/src/seal.rs).
 */
public final class Vault {
    private static final byte DONE = 0;
    /** What was sealed cannot be opened, now or later. */
    private static final byte LOST = 1;
    /** The key store does not work at the moment. */
    private static final byte UNAVAILABLE = 2;

    private static final String PROVIDER = "AndroidKeyStore";
    private static final String ALIAS = "zalor.seal.v1";
    private static final String CIPHER = "AES/GCM/NoPadding";
    private static final int TAG_BITS = 128;
    /** One at a time: two first uses must not each make a key. */
    private static final Object LOCK = new Object();

    public byte[] seal(byte[] context, byte[] plain) {
        synchronized (LOCK) {
            try {
                Cipher cipher;
                try {
                    cipher = encrypting(context, key(true));
                } catch (KeyPermanentlyInvalidatedException e) {
                    // Nothing sealed with it can be opened either.
                    keystore().deleteEntry(ALIAS);
                    cipher = encrypting(context, key(true));
                }
                byte[] sealed = cipher.doFinal(plain);
                byte[] iv = cipher.getIV();
                byte[] out = new byte[2 + iv.length + sealed.length];
                out[0] = DONE;
                out[1] = (byte) iv.length;
                System.arraycopy(iv, 0, out, 2, iv.length);
                System.arraycopy(sealed, 0, out, 2 + iv.length, sealed.length);
                return out;
            } catch (GeneralSecurityException | IOException | RuntimeException e) {
                return reply(UNAVAILABLE, e.getClass().getSimpleName());
            }
        }
    }

    public byte[] open(byte[] context, byte[] sealed) {
        synchronized (LOCK) {
            int iv = sealed.length == 0 ? 0 : sealed[0] & 0xff;
            if (iv == 0 || sealed.length < 1 + iv + TAG_BITS / 8) {
                return reply(LOST, "too short");
            }
            try {
                SecretKey key = key(false);
                if (key == null) {
                    // A key that is listed but not handed out may come back.
                    return keystore().containsAlias(ALIAS)
                            ? reply(UNAVAILABLE, "the key is not handed out")
                            : reply(LOST, "the key is gone");
                }
                Cipher cipher = Cipher.getInstance(CIPHER);
                cipher.init(Cipher.DECRYPT_MODE, key, new GCMParameterSpec(TAG_BITS, sealed, 1, iv));
                cipher.updateAAD(context);
                byte[] plain = cipher.doFinal(sealed, 1 + iv, sealed.length - 1 - iv);
                byte[] out = new byte[1 + plain.length];
                out[0] = DONE;
                System.arraycopy(plain, 0, out, 1, plain.length);
                return out;
            } catch (KeyPermanentlyInvalidatedException e) {
                return reply(LOST, "the key was invalidated");
            } catch (AEADBadTagException e) {
                return reply(transientFailure(e) ? UNAVAILABLE : LOST, "it does not open");
            } catch (GeneralSecurityException | IOException | RuntimeException e) {
                return reply(UNAVAILABLE, e.getClass().getSimpleName());
            }
        }
    }

    private static Cipher encrypting(byte[] context, SecretKey key)
            throws GeneralSecurityException {
        Cipher cipher = Cipher.getInstance(CIPHER);
        // The Keystore chooses the IV.
        cipher.init(Cipher.ENCRYPT_MODE, key);
        cipher.updateAAD(context);
        return cipher;
    }

    /** Android 13 says whether the Keystore's own failure may pass. */
    private static boolean transientFailure(Throwable error) {
        if (Build.VERSION.SDK_INT >= 33) {
            for (Throwable e = error; e != null; e = e.getCause()) {
                if (e instanceof android.security.KeyStoreException) {
                    return ((android.security.KeyStoreException) e).isTransientFailure();
                }
            }
        }
        return false;
    }

    private static KeyStore keystore() throws GeneralSecurityException, IOException {
        KeyStore store = KeyStore.getInstance(PROVIDER);
        store.load(null);
        return store;
    }

    /**
     * The key; null when there is none and none is to be made. A Keystore that fails throws,
     * which is not the same as having no key.
     */
    private static SecretKey key(boolean create) throws GeneralSecurityException, IOException {
        KeyStore store = keystore();
        Key key = store.getKey(ALIAS, null);
        if (key != null || !create) {
            return (SecretKey) key;
        }
        // Making a key under a name that has one would replace it, and all it sealed.
        if (store.containsAlias(ALIAS)) {
            throw new KeyStoreException("the key is not handed out");
        }
        KeyGenerator generator =
                KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, PROVIDER);
        generator.init(new KeyGenParameterSpec.Builder(
                ALIAS, KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build());
        return generator.generateKey();
    }

    private static byte[] reply(byte status, String why) {
        byte[] text = why.getBytes(StandardCharsets.UTF_8);
        byte[] out = new byte[1 + text.length];
        out[0] = status;
        System.arraycopy(text, 0, out, 1, text.length);
        return out;
    }
}
