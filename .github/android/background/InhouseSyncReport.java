package com.local.inhousenotes;

import org.json.JSONArray;
import org.json.JSONObject;

/** WorkManager must retry incomplete reports, including storage read errors. */
final class InhouseSyncReport {
    static boolean drained(JSONObject result) {
        if (result == null || !Boolean.FALSE.equals(result.opt("busy"))) return false;
        Object pending = result.opt("pending");
        JSONArray errors = result.optJSONArray("errors");
        return pending instanceof Number && ((Number) pending).doubleValue() == 0.0
                && errors != null && errors.length() == 0;
    }
    private InhouseSyncReport() {}
}
