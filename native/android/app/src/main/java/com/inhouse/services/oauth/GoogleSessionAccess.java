package com.inhouse.services.oauth;

import android.content.Context;

/** Native access to the shared Inhouse grant; the vendored provider keeps these calls package-private. */
public final class GoogleSessionAccess {
    private GoogleSessionAccess() {}

    /** Own grant, or one from another installed Inhouse app; "" = none. May ask other apps: not on the UI thread. */
    public static String discover(Context context) {
        String value = GoogleSessionProvider.discover(context);
        return value == null ? "" : value;
    }

    public static void write(Context context, String value) throws Exception {
        GoogleSessionProvider.write(context, value);
    }
}
