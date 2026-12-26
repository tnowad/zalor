package io.github.tnowad.zalor;

import android.telecom.Connection;
import android.telecom.ConnectionRequest;
import android.telecom.ConnectionService;
import android.telecom.DisconnectCause;
import android.telecom.PhoneAccountHandle;

/**
 * Telecom's way in for {@link CallTelecom}: before Android 14 it asks here for the call's
 * connection; from 14 it only binds the service, so that the app may open its screens.
 */
public final class ZalorConnectionService extends ConnectionService {
    @Override
    public Connection onCreateIncomingConnection(
            PhoneAccountHandle account, ConnectionRequest request) {
        return connection();
    }

    @Override
    public Connection onCreateOutgoingConnection(
            PhoneAccountHandle account, ConnectionRequest request) {
        return connection();
    }

    @Override
    public void onCreateIncomingConnectionFailed(
            PhoneAccountHandle account, ConnectionRequest request) {
        CallTelecom.refused();
    }

    @Override
    public void onCreateOutgoingConnectionFailed(
            PhoneAccountHandle account, ConnectionRequest request) {
        CallTelecom.refused();
    }

    /** A request with no call of ours behind it (a new process) fails. */
    private static Connection connection() {
        Connection made = CallTelecom.connection();
        return made != null ? made
                : Connection.createFailedConnection(new DisconnectCause(DisconnectCause.CANCELED));
    }
}
