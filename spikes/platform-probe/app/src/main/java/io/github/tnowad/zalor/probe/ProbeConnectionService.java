package io.github.tnowad.zalor.probe;

import android.telecom.Connection;
import android.telecom.ConnectionRequest;
import android.telecom.ConnectionService;
import android.telecom.PhoneAccountHandle;

public final class ProbeConnectionService extends ConnectionService {
    @Override
    public Connection onCreateIncomingConnection(PhoneAccountHandle account,
            ConnectionRequest request) {
        Telecom telecom = Telecom.connecting;
        Telecom.connecting = null;
        if (telecom == null || CallService.running == null) {
            return Connection.createCanceledConnection();
        }
        return telecom.connection("Test Caller");
    }

    @Override
    public void onCreateIncomingConnectionFailed(PhoneAccountHandle account,
            ConnectionRequest request) {
        if (Telecom.connecting != null) {
            Telecom.connecting.refused();
            Telecom.connecting = null;
        }
    }
}
