package com.local.inhousenotes;

import org.json.JSONObject;

/** Run with java -ea and the JVM org.json implementation on the classpath. */
public final class InhouseSyncReportTest {
    public static void main(String[] args) throws Exception {
        assert !InhouseSyncReport.drained(null);
        JSONObject report = new JSONObject();
        assert !InhouseSyncReport.drained(report);
        report.put("pending", 0).put("busy", false);
        assert !InhouseSyncReport.drained(report);
        report.put("errors", new org.json.JSONArray());
        assert InhouseSyncReport.drained(report);
        assert !InhouseSyncReport.drained(report.put("pending", 1));
        assert !InhouseSyncReport.drained(report.put("pending", "0"));
        assert !InhouseSyncReport.drained(report.put("pending", 0).put("busy", true));
        assert !InhouseSyncReport.drained(report.put("busy", false).put("errors", new org.json.JSONArray().put("store failed")));
    }
}
