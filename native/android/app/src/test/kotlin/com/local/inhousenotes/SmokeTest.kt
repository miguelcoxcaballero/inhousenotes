package com.local.inhousenotes

import android.graphics.*
import android.hardware.HardwareBuffer
import android.media.ImageReader
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.io.File

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36])
class SmokeTest {
    @Test fun hardware() {
        val node = RenderNode("a").apply { setPosition(0, 0, 200, 200) }
        node.beginRecording().apply {
            println("hw " + isHardwareAccelerated)
            drawColor(Color.WHITE)
            drawCircle(100f, 100f, 50f, Paint(1).apply { color = Color.RED; maskFilter = BlurMaskFilter(10f, BlurMaskFilter.Blur.NORMAL) })
            drawRect(10f, 10f, 40f, 40f, Paint().apply { color = Color.BLUE })
        }
        node.endRecording()
        val fx = RenderNode("b").apply { setPosition(0, 0, 200, 200); setRenderEffect(RenderEffect.createBlurEffect(8f, 8f, Shader.TileMode.CLAMP)) }
        fx.beginRecording().drawRenderNode(node); fx.endRecording()
        val root = RenderNode("r").apply { setPosition(0, 0, 200, 400) }
        root.beginRecording().apply { drawRenderNode(node); translate(0f, 200f); drawRenderNode(fx) }; root.endRecording()
        val reader = ImageReader.newInstance(200, 400, PixelFormat.RGBA_8888, 1)
        val r = HardwareRenderer().apply { setSurface(reader.surface); setContentRoot(root); start() }
        r.createRenderRequest().setWaitForPresent(true).syncAndDraw()
        val image = reader.acquireLatestImage()
        println("image " + image)
        val b = Bitmap.createBitmap(200, 400, Bitmap.Config.ARGB_8888)
        b.copyPixelsFromBuffer(image.planes[0].buffer)
        File(System.getProperty("ihn.shots")!!).mkdirs()
        File(System.getProperty("ihn.shots")!!, "smoke.png").outputStream().use { b.compress(Bitmap.CompressFormat.PNG, 100, it) }
        assertEquals(Color.BLUE, b.getPixel(20, 20))
    }
}
