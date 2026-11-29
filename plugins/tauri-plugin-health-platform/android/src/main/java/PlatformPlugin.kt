package com.zuchiangmai.health.platform

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import androidx.core.content.FileProvider
import androidx.activity.result.ActivityResult
import androidx.health.connect.client.PermissionController
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.Permission
import app.tauri.annotation.PermissionCallback
import app.tauri.annotation.TauriPlugin
import app.tauri.PermissionState
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.File
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject

@InvokeArg
class IdArgs {
    lateinit var id: String
}

@InvokeArg
class ShareArgs {
    lateinit var path: String
    var mime: String? = null
}

@InvokeArg
class ConfirmArgs {
    lateinit var title: String
    lateinit var message: String
    lateinit var ok: String
    lateinit var cancel: String
}

@InvokeArg
class IndicatorArgs {
    var show: Boolean = false
    var paused: Boolean = false
    var until: Long = 0
    var channel: String = ""
    var title: String = ""
    var text: String = ""
}

@InvokeArg
class SecretArgs {
    lateinit var text: String
}

@InvokeArg
class AwakeArgs {
    var on: Boolean = false
}

@InvokeArg
class StoreArgs {
    lateinit var id: String
    lateinit var value: String
}

/**
 * Native services for the mobile shell. Keys: sealed with a non-exportable AES-GCM key in the Android Keystore,
 * the sealed bytes in private SharedPreferences; a restored backup can't be unsealed on another device.
 * Keep the prefs name and ALIAS unchanged: existing keys are stored under them.
 */
// notifications: the ongoing one while Agent access is open (Android 13+ asks)
@TauriPlugin(
    permissions = [
        Permission(strings = [android.Manifest.permission.POST_NOTIFICATIONS], alias = "notifications")
    ]
)
class PlatformPlugin(private val activity: Activity) : Plugin(activity) {
    private val prefs get() = activity.getSharedPreferences("health-keys", Context.MODE_PRIVATE)
    private val health by lazy { HealthConnect(activity.applicationContext) }
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    /** Runs a Health Connect call off the main thread; its error is the store's own words */
    private fun store(invoke: Invoke, f: suspend () -> JSObject?) {
        scope.launch {
            try {
                val r = f()
                if (r == null) invoke.resolve() else invoke.resolve(r)
            } catch (e: Exception) {
                invoke.reject(e.message ?: e.toString())
            }
        }
    }

    // Health Connect, with the plugin calls iOS answers from HealthKit (health-runtime/src/syshealth.rs)
    @Command
    fun healthAvailable(invoke: Invoke) {
        invoke.resolve(JSObject().put("available", health.available))
    }

    @Command
    fun healthAuthorize(invoke: Invoke) {
        if (!health.available) return invoke.reject("Health Connect is not installed")
        // the runtime calls from a worker thread; an activity is started from the main one
        activity.runOnUiThread {
            try {
                val intent = PermissionController.createRequestPermissionResultContract().createIntent(activity, health.permissions())
                startActivityForResult(invoke, intent, "healthAuthorized")
            } catch (e: Exception) {
                invoke.reject(e.message ?: e.toString())
            }
        }
    }

    @ActivityCallback
    fun healthAuthorized(invoke: Invoke, result: ActivityResult) {
        store(invoke) {
            val granted = androidx.health.connect.client.HealthConnectClient.getOrCreate(activity).permissionController.getGrantedPermissions()
            if (granted.isEmpty()) throw IllegalStateException("Health Connect access was not given")
            null
        }
    }

    @Command
    fun healthEarliest(invoke: Invoke) {
        store(invoke) { JSObject().put("ms", health.earliestMs()) }
    }

    @Command
    fun healthRead(invoke: Invoke) {
        val a = invoke.getArgs()
        store(invoke) { JSObject().put("samples", health.read(a.getLong("from_ms"), a.getLong("to_ms"))) }
    }

    @Command
    fun healthChanged(invoke: Invoke) {
        val anchors = invoke.getArgs().optJSONObject("anchors")
        store(invoke) {
            val (days, token, types) = health.changed(
                anchors?.optString("token")?.takeIf { it.isNotEmpty() },
                anchors?.optString("types"),
            )
            JSObject().put("days", JSONArray(days)).put("anchors", JSONObject().put("token", token).put("types", types))
        }
    }

    @Command
    fun healthOwn(invoke: Invoke) {
        store(invoke) { JSObject().put("samples", health.own()) }
    }

    @Command
    fun healthWrite(invoke: Invoke) {
        val samples = invoke.getArgs().getJSONArray("samples")
        store(invoke) {
            health.write(samples)
            null
        }
    }

    @Command
    fun healthDelete(invoke: Invoke) {
        val ids = invoke.getArgs().getJSONArray("ids")
        store(invoke) {
            health.delete((0 until ids.length()).map { ids.getString(it) })
            null
        }
    }

    @Command
    fun keyLoad(invoke: Invoke) {
        try {
            val args = invoke.parseArgs(IdArgs::class.java)
            val sealed = prefs.getString(args.id, null)
            val ret = JSObject()
            ret.put("value", if (sealed == null) JSONObject.NULL else unseal(sealed))
            invoke.resolve(ret)
        } catch (e: Exception) {
            invoke.reject("keystore read failed: ${e.message}")
        }
    }

    @Command
    fun keyStore(invoke: Invoke) {
        try {
            val args = invoke.parseArgs(StoreArgs::class.java)
            if (!prefs.edit().putString(args.id, seal(args.value)).commit()) {
                throw IllegalStateException("could not save")
            }
            invoke.resolve()
        } catch (e: Exception) {
            invoke.reject("keystore write failed: ${e.message}")
        }
    }

    @Command
    fun keyDelete(invoke: Invoke) {
        try {
            val args = invoke.parseArgs(IdArgs::class.java)
            if (!prefs.edit().remove(args.id).commit()) {
                throw IllegalStateException("could not save")
            }
            invoke.resolve()
        } catch (e: Exception) {
            invoke.reject("keystore delete failed: ${e.message}")
        }
    }

    /** A yes/no question the runtime worded (opening the agent interface); resolves with the answer. */
    @Command
    fun confirm(invoke: Invoke) {
        val args = invoke.parseArgs(ConfirmArgs::class.java)
        activity.runOnUiThread {
            var answered = false
            fun answer(ok: Boolean) {
                if (!answered) {
                    answered = true
                    invoke.resolve(JSObject().put("ok", ok))
                }
            }
            val dialog = android.app.AlertDialog.Builder(activity)
                .setTitle(args.title)
                .setMessage(args.message)
                .setPositiveButton(args.ok) { _, _ -> answer(true) }
                .setNegativeButton(args.cancel) { _, _ -> answer(false) }
                .setOnDismissListener { answer(false) }
                .show()
            // no tap on Allow through another app's overlay
            dialog.getButton(android.content.DialogInterface.BUTTON_POSITIVE)?.filterTouchesWhenObscured = true
        }
    }

    /**
     * While Agent access is open: an ongoing notification counting down to its end, like a hotspot's; tapping it
     * opens the Agent access page (physimind://agents), where it closes. Gone when `show` is false.
     */
    @Command
    fun agentIndicator(invoke: Invoke) {
        val a = invoke.parseArgs(IndicatorArgs::class.java)
        val nm = activity.getSystemService(Context.NOTIFICATION_SERVICE) as android.app.NotificationManager
        if (!a.show) {
            nm.cancel(AGENT_NOTE)
            invoke.resolve()
            return
        }
        // in the status bar like a hotspot's mark, yet silent: default importance (a low one is hidden from the
        // status bar), no sound, no vibration, no pop-up (that would need a high one). A channel's importance can't
        // change once made, hence a new id; the first one goes.
        nm.deleteNotificationChannel("agent-access")
        nm.createNotificationChannel(
            android.app.NotificationChannel(AGENT_CHANNEL, a.channel, android.app.NotificationManager.IMPORTANCE_DEFAULT).apply {
                setSound(null, null)
                enableVibration(false)
                setShowBadge(false)
            }
        )
        val open = Intent(Intent.ACTION_VIEW, android.net.Uri.parse("physimind://agents")).setPackage(activity.packageName)
        val tap = android.app.PendingIntent.getActivity(
            activity, 0, open,
            android.app.PendingIntent.FLAG_IMMUTABLE or android.app.PendingIntent.FLAG_UPDATE_CURRENT
        )
        val note = android.app.Notification.Builder(activity, AGENT_CHANNEL)
            .setSmallIcon(R.drawable.health_agent_stat)
            .setContentTitle(a.title)
            .setContentText(a.text)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setCategory(android.app.Notification.CATEGORY_STATUS)
            .setContentIntent(tap)
            // the time left, counted down by the system
            .setWhen(a.until)
            .setShowWhen(true)
            .setUsesChronometer(true)
            .setChronometerCountDown(true)
            .build()
        try {
            nm.notify(AGENT_NOTE, note)
        } catch (e: SecurityException) {
            // notifications not allowed: access stays open without its notification
        }
        invoke.resolve()
    }

    /**
     * Android 13+: asks to post notifications (the indicator) and answers once the person has, so access opens after
     * it and its notification can be posted. Allowed or not, access opens.
     */
    @Command
    fun askIndicatorPermission(invoke: Invoke) {
        if (android.os.Build.VERSION.SDK_INT >= 33 && getPermissionState("notifications") != PermissionState.GRANTED) {
            requestPermissionForAlias("notifications", invoke, "indicatorPermissionAnswered")
        } else {
            invoke.resolve()
        }
    }

    @PermissionCallback
    fun indicatorPermissionAnswered(invoke: Invoke) {
        invoke.resolve()
    }

    /** A secret on the clipboard, marked sensitive: the clipboard preview and keyboards don't show it. */
    @Command
    fun copySecret(invoke: Invoke) {
        val args = invoke.parseArgs(SecretArgs::class.java)
        activity.runOnUiThread {
            val clip = android.content.ClipData.newPlainText("PhysiMind", args.text)
            clip.description.extras = android.os.PersistableBundle().apply {
                // ClipDescription.EXTRA_IS_SENSITIVE from Android 13; the same key is honoured before it
                putBoolean("android.content.extra.IS_SENSITIVE", true)
            }
            val cm = activity.getSystemService(Context.CLIPBOARD_SERVICE) as android.content.ClipboardManager
            cm.setPrimaryClip(clip)
            invoke.resolve()
        }
    }

    /** Keeps the screen on while agents may read (the app must stay in the foreground to answer them). */
    @Command
    fun keepAwake(invoke: Invoke) {
        val args = invoke.parseArgs(AwakeArgs::class.java)
        activity.runOnUiThread {
            val flag = android.view.WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON
            if (args.on) activity.window.addFlags(flag) else activity.window.clearFlags(flag)
            invoke.resolve()
        }
    }

    /** The system share sheet for a file the app wrote in its cache directory (exports, backups). */
    @Command
    fun share(invoke: Invoke) {
        try {
            val args = invoke.parseArgs(ShareArgs::class.java)
            val uri = FileProvider.getUriForFile(activity, activity.packageName + ".fileprovider", File(args.path))
            val send = Intent(Intent.ACTION_SEND)
                .setType(args.mime ?: "application/octet-stream")
                .putExtra(Intent.EXTRA_STREAM, uri)
                .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            // the runtime calls from a worker thread; an activity is started from the main one
            activity.runOnUiThread {
                try {
                    activity.startActivity(Intent.createChooser(send, null))
                    invoke.resolve()
                } catch (e: Exception) {
                    invoke.reject("share failed: ${e.message}")
                }
            }
        } catch (e: Exception) {
            invoke.reject("share failed: ${e.message}")
        }
    }

    private fun wrappingKey(): SecretKey {
        val ks = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (ks.getKey(ALIAS, null) as SecretKey?)?.let { return it }
        val spec = KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .build()
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore").apply { init(spec) }.generateKey()
    }

    /** iv (12 bytes) ‖ AES-GCM ciphertext, base64. */
    private fun seal(value: String): String {
        val c = Cipher.getInstance(TRANSFORM).apply { init(Cipher.ENCRYPT_MODE, wrappingKey()) }
        return Base64.encodeToString(c.iv + c.doFinal(value.toByteArray()), Base64.NO_WRAP)
    }

    private fun unseal(sealed: String): String {
        val bytes = Base64.decode(sealed, Base64.NO_WRAP)
        val c = Cipher.getInstance(TRANSFORM)
        c.init(Cipher.DECRYPT_MODE, wrappingKey(), GCMParameterSpec(128, bytes, 0, 12))
        return String(c.doFinal(bytes, 12, bytes.size - 12))
    }

    companion object {
        private const val ALIAS = "health-root-wrap"
        /** The Agent access notification and its channel */
        private const val AGENT_NOTE = 4701
        private const val AGENT_CHANNEL = "agent-access-open"
        private const val TRANSFORM = "AES/GCM/NoPadding"
    }
}
