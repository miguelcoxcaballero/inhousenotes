package com.local.inhousenotes

import com.local.inhousenotes.services.Intl
import com.local.inhousenotes.sync.BackgroundSync
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36])
class SyncTest {
    @Test fun oneRequestUntilAWorkerReads() {
        val h = BackgroundSync.Handoff()
        val asked = ArrayList<Boolean>(); val fail = ArrayList<() -> Unit>()
        val submit = { f: Boolean, no: () -> Unit -> asked += f; fail += no; Unit }
        h.schedule(submit); h.schedule(submit); h.schedule(submit)
        assertEquals(listOf(false), asked)
        h.scanStarting(); h.schedule(submit); h.schedule(submit)
        assertEquals("the next edit gets a successor", listOf(false, true), asked)
        fail[0].invoke(); assertEquals("a late answer is ignored", 2, asked.size)
        fail[1].invoke(); assertEquals("asked again once", 3, asked.size)
        fail[2].invoke(); assertEquals(3, asked.size)
        h.schedule(submit); h.cancelled(); fail[fail.size - 1].invoke()
        assertEquals(4, asked.size)
        h.schedule(submit); assertEquals("after a sign-out nothing has been read", false, asked.last())
    }

    @Test fun onlyAFullReportIsDone() {
        assertTrue(BackgroundSync.drained("""{"busy":false,"pending":0,"errors":[]}"""))
        for (j in listOf("", "{}", """{"busy":true,"pending":0,"errors":[]}""", """{"busy":false,"pending":1,"errors":[]}""", """{"busy":false,"pending":0,"errors":["x"]}""", """{"busy":false,"pending":0}""", """{"pending":0,"errors":[]}"""))
            assertFalse(j, BackgroundSync.drained(j))
    }

    @Test fun order() {
        val s = "\u0000"
        assertTrue(Intl.run(1, "a${s}B").toDouble() < 0)
        assertEquals("ÑANDÚ", Intl.run(3, "ñandú"))
        assertEquals("ñandú", Intl.run(2, "ÑANDÚ"))
    }
}
