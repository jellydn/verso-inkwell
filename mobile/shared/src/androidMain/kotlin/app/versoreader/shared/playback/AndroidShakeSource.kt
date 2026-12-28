package app.versoreader.shared.playback

import android.content.Context
import android.hardware.Sensor
import android.hardware.SensorEvent
import android.hardware.SensorEventListener
import android.hardware.SensorManager
import android.os.PowerManager
import app.versoreader.shared.core.VersoLog

/**
 * Shakes from the accelerometer, on the main thread. With the screen off Android sends its samples
 * only to an app with a foreground service, which [VersoAudioService] stays for ten minutes after a
 * pause, and only while the processor is awake. Nothing else keeps it awake once the audio paused,
 * so this does, for at most [LONGEST_MS]. A phone may still turn the sensor off with the screen.
 */
class AndroidShakeSource(private val context: Context) : ShakeSource {
    private var listener: SensorEventListener? = null
    private var awake: PowerManager.WakeLock? = null

    override fun start(onShake: () -> Unit) {
        stop()
        val sensors = context.getSystemService(SensorManager::class.java) ?: return
        val sensor = sensors.getDefaultSensor(Sensor.TYPE_ACCELEROMETER) ?: return
        val detector = ShakeDetector()
        val next = object : SensorEventListener {
            override fun onSensorChanged(event: SensorEvent) {
                // Samples on their way when it stopped still arrive.
                if (listener !== this) return
                val (x, y, z) = event.values
                if (detector.add(x, y, z, event.timestamp)) onShake()
            }

            override fun onAccuracyChanged(sensor: Sensor?, accuracy: Int) = Unit
        }
        listener = next
        if (!sensors.registerListener(next, sensor, SensorManager.SENSOR_DELAY_GAME)) {
            VersoLog.w("Audio", "the accelerometer can't be used")
            return stop()
        }
        awake = context.getSystemService(PowerManager::class.java)
            ?.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "verso:shake")
            ?.apply {
                setReferenceCounted(false)
                acquire(LONGEST_MS)
            }
    }

    override fun stop() {
        listener?.let { context.getSystemService(SensorManager::class.java)?.unregisterListener(it) }
        listener = null
        awake?.release()
        awake = null
    }

    private companion object {
        /** Longer than the sleep timer listens: 30 s before the pause and 20 s after. */
        const val LONGEST_MS = 120_000L
    }
}
