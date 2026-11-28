package com.aaronyang.lanclipboard

import android.app.Activity
import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.ContentResolver
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Process
import android.provider.DocumentsContract
import android.provider.OpenableColumns
import android.provider.Settings
import android.webkit.MimeTypeMap
import android.webkit.WebView
import androidx.activity.result.ActivityResult
import androidx.appcompat.app.AppCompatActivity
import androidx.core.content.FileProvider
import androidx.core.content.IntentCompat
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Channel
import app.tauri.plugin.Invoke
import app.tauri.plugin.Plugin
import java.io.File
import java.util.Locale
import kotlin.concurrent.thread

private const val FILE_LIMIT = 4L * 1024 * 1024 * 1024
private const val IMAGE_LIMIT = 128L * 1024 * 1024
private const val APK_MIME = "application/vnd.android.package-archive"

@InvokeArg
class CaptureArgs {
    var directory: String = ""
    var id: String = ""
}

@InvokeArg
class WatchSharesArgs { lateinit var channel: Channel }

@InvokeArg
class WriteArgs {
    var text: String? = null
    var paths: List<String> = listOf()
    var image: Boolean = false
}

@InvokeArg
class FileActionArgs {
    var path: String = ""
    var action: String = ""
}

@TauriPlugin
class AndroidClipboardPlugin(private val activity: Activity) : Plugin(activity) {
    private val resolver get() = activity.contentResolver
    private val clipboard get() = activity.getSystemService(ClipboardManager::class.java)
    private val shares get() = (activity as MainActivity).shares
    private var multicast: WifiManager.MulticastLock? = null

    override fun load(webView: WebView) {
        enableMulticast()
    }

    override fun onResume(activity: AppCompatActivity) {
        enableMulticast()
    }

    override fun onPause(activity: AppCompatActivity) {
        multicast?.takeIf { it.isHeld }?.release()
    }

    private fun enableMulticast() {
        val lock = multicast ?: activity.applicationContext.getSystemService(WifiManager::class.java)
            ?.createMulticastLock("lan-clipboard")?.also {
                it.setReferenceCounted(false)
                multicast = it
            }
        if (lock != null && !lock.isHeld) {
            try { lock.acquire() } catch (_: SecurityException) { }
        }
    }

    @Command
    fun read(invoke: Invoke) = respond(invoke) {
        val clip = clipboard.primaryClip ?: error("剪贴板为空。请复制内容后回到此应用。")
        val items = (0 until clip.itemCount).map(clip::getItemAt)
        val uris = items.mapNotNull { it.uri }.filter { it.scheme == ContentResolver.SCHEME_CONTENT }
        if (uris.isNotEmpty()) {
            capture(invoke, uris)
        } else {
            val text = items.mapNotNull { it.text?.toString() }.joinToString("\n")
            captureText(invoke, text, "剪贴板没有可共享的文本、图片或文件")
        }
    }

    @Command
    fun watchShares(invoke: Invoke) = respond(invoke) {
        val channel = invoke.parseArgs(WatchSharesArgs::class.java).channel
        shares.onChange = { channel.sendObject(true) }
        if (shares.first != null) shares.onChange?.invoke()
        invoke.resolve()
    }

    @Command
    fun pendingShare(invoke: Invoke) {
        val id = shares.first?.id
        if (id == null) invoke.resolve() else invoke.resolveObject(id)
    }

    @Command
    fun finishShare(invoke: Invoke) = respond(invoke) {
        shares.finish(invoke.parseArgs(CaptureArgs::class.java).id)
        invoke.resolve()
    }

    @Command
    fun readShare(invoke: Invoke) = respond(invoke) {
        val id = invoke.parseArgs(CaptureArgs::class.java).id
        val intent = shares.first?.takeIf { it.id == id }?.intent ?: error("这次分享已处理")
        val clip = intent.clipData
        val items = if (clip == null) emptyList() else (0 until clip.itemCount).map(clip::getItemAt)
        val streams = if (intent.action == Intent.ACTION_SEND_MULTIPLE) {
            IntentCompat.getParcelableArrayListExtra(intent, Intent.EXTRA_STREAM, Uri::class.java).orEmpty()
        } else {
            listOfNotNull(IntentCompat.getParcelableExtra(intent, Intent.EXTRA_STREAM, Uri::class.java))
        }
        val uris = streams.ifEmpty { items.mapNotNull { it.uri } }.distinct()
        if (uris.isNotEmpty()) {
            require(uris.all { uri ->
                uri.scheme == ContentResolver.SCHEME_CONTENT &&
                    activity.checkUriPermission(uri, Process.myPid(), Process.myUid(),
                        Intent.FLAG_GRANT_READ_URI_PERMISSION) == PackageManager.PERMISSION_GRANTED
            }) { "分享来源未授予文件读取权限，请从原应用重新分享" }
            capture(invoke, uris, intent.type)
        } else {
            val text = intent.getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString()
                ?.takeIf { it.isNotEmpty() } ?: items.mapNotNull { it.text?.toString() }.joinToString("\n")
            captureText(invoke, text, "这次分享没有可发布的文本、图片或文件")
        }
    }

    private fun captureText(invoke: Invoke, text: String, emptyMessage: String) {
        require(text.isNotEmpty()) { emptyMessage }
        require(text.toByteArray().size <= 4 * 1024 * 1024) { "单次共享的文本不超过 4 MiB" }
        invoke.resolveObject(mapOf("text" to text))
    }

    @Command
    fun pick(invoke: Invoke) = respond(invoke) {
        val intent = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
            addCategory(Intent.CATEGORY_OPENABLE)
            type = "*/*"
            putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
        }
        startActivityForResult(invoke, intent, "picked")
    }

    @ActivityCallback
    fun picked(invoke: Invoke, result: ActivityResult) = respond(invoke) {
        val selection = result.data
        if (result.resultCode != Activity.RESULT_OK || selection == null) {
            invoke.resolveObject(mapOf("cancelled" to true))
            return@respond
        }
        val clip = selection.clipData
        val uris = if (clip == null) listOfNotNull(selection.data)
            else (0 until clip.itemCount).mapNotNull { clip.getItemAt(it).uri }
        capture(invoke, uris.distinct())
    }

    private fun capture(invoke: Invoke, uris: List<Uri>, offeredType: String? = null) {
        val directory = File(invoke.parseArgs(CaptureArgs::class.java).directory).canonicalFile
        check(directory.isDirectory && directory.path.startsWith(activity.cacheDir.canonicalPath + File.separator))
        require(uris.size in 1..128) { "请选择 1–128 个文件" }
        worker(invoke) {
            val image = uris.size == 1 && (resolver.getType(uris[0]) ?: offeredType) in
                setOf("image/png", "image/jpeg", "image/webp")
            var remaining = if (image) IMAGE_LIMIT else FILE_LIMIT
            val buffer = ByteArray(128 * 1024)
            val paths = uris.mapIndexed { index, uri ->
                require(uri.scheme == ContentResolver.SCHEME_CONTENT) { "系统未提供可读取的文件" }
                val child = File(directory, index.toString())
                check(child.mkdir()) { "无法创建临时目录" }
                val file = File(child, displayName(uri, index))
                val source = resolver.openInputStream(uri) ?: error("无法读取选中的文件")
                source.use { input ->
                    file.outputStream().buffered().use { output ->
                        while (true) {
                            val count = input.read(buffer)
                            if (count < 0) break
                            remaining -= count
                            require(remaining >= 0) {
                                if (image) "图片大小超过 128 MiB" else "文件总大小超过 4 GiB"
                            }
                            output.write(buffer, 0, count)
                        }
                    }
                }
                file.absolutePath
            }
            invoke.resolveObject(mapOf("paths" to paths, "image" to image))
        }
    }

    private fun displayName(uri: Uri, index: Int): String {
        val name = resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
            ?.use { if (it.moveToFirst()) it.getString(0) else null }.orEmpty()
        val clean = name.map { if (it.isISOControl() || it in "<>:\"/\\|?*") '_' else it }
            .joinToString("").trim().trimEnd('.', ' ')
        if (clean.isEmpty()) return "文件-" + (index + 1)
        val suffix = clean.substringAfterLast('.', "").take(12)
        val stem = clean.substringBeforeLast('.', clean).take(48)
        return if (suffix.isNotEmpty()) stem + "." + suffix else clean.take(48)
    }

    @Command
    fun write(invoke: Invoke) = respond(invoke) {
        val args = invoke.parseArgs(WriteArgs::class.java)
        val text = args.text
        val clip = if (text != null) {
            ClipData.newPlainText("局域网剪贴板", text)
        } else {
            require(args.paths.isNotEmpty()) { "没有可复制的文件" }
            val files = args.paths.map(::storedFile)
            val first = files.first()
            val mime = if (args.image) "image/png" else mime(first)
            ClipData(first.name, arrayOf(mime, ClipDescription.MIMETYPE_TEXT_URILIST),
                ClipData.Item(uri(first))).also { data ->
                files.drop(1).forEach { data.addItem(resolver, ClipData.Item(uri(it))) }
            }
        }
        activity.runOnUiThread {
            respond(invoke) {
                clipboard.setPrimaryClip(clip)
                invoke.resolve()
            }
        }
    }

    @Command
    fun fileAction(invoke: Invoke) = respond(invoke) {
        val args = invoke.parseArgs(FileActionArgs::class.java)
        val file = storedFile(args.path, allowFolder = args.action == "save")
        when (args.action) {
            "save" -> {
                val intent = if (file.isDirectory) Intent(Intent.ACTION_OPEN_DOCUMENT_TREE)
                    else Intent(Intent.ACTION_CREATE_DOCUMENT).apply {
                        addCategory(Intent.CATEGORY_OPENABLE)
                        type = mime(file)
                        putExtra(Intent.EXTRA_TITLE, file.name)
                    }
                startActivityForResult(invoke, intent, "saved")
            }
            "install" -> {
                require(mime(file) == APK_MIME) { "请选择 APK 文件" }
                if (Build.VERSION.SDK_INT >= 26 && !activity.packageManager.canRequestPackageInstalls()) {
                    launch(invoke, Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:" + activity.packageName)),
                        "授权后返回历史记录，再点一次「安装」")
                } else {
                    launch(invoke, viewIntent(file, APK_MIME), "已打开 Android 安装确认")
                }
            }
            "open" -> launch(invoke, viewIntent(file, mime(file)), "已打开文件")
            "share" -> {
                val content = uri(file)
                val intent = Intent(Intent.ACTION_SEND).apply {
                    type = mime(file)
                    putExtra(Intent.EXTRA_STREAM, content)
                    clipData = ClipData.newUri(resolver, file.name, content)
                    addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                }
                launch(invoke, Intent.createChooser(intent, null), "已打开分享菜单")
            }
            else -> error("此内容不支持该操作")
        }
    }

    @ActivityCallback
    fun saved(invoke: Invoke, result: ActivityResult) = respond(invoke) {
        val destination = result.data?.data
        if (result.resultCode != Activity.RESULT_OK || destination == null) {
            invoke.resolveObject("已取消保存")
            return@respond
        }
        val file = storedFile(invoke.parseArgs(FileActionArgs::class.java).path, allowFolder = true)
        worker(invoke) {
            if (file.isDirectory) {
                val root = DocumentsContract.buildDocumentUriUsingTree(destination, DocumentsContract.getTreeDocumentId(destination))
                val pending = ArrayDeque<Pair<File, Uri>>()
                pending.add(file to root)
                while (pending.isNotEmpty()) {
                    val (source, parent) = pending.removeLast()
                    val type = if (source.isDirectory) DocumentsContract.Document.MIME_TYPE_DIR else mime(source)
                    val output = DocumentsContract.createDocument(resolver, parent, type, source.name)
                        ?: error("无法在所选目录创建文件")
                    if (source.isDirectory) {
                        val children = source.listFiles() ?: error("无法读取收到的文件夹")
                        children.forEach { pending.add(it to output) }
                    } else {
                        copy(source, output)
                    }
                }
            } else {
                copy(file, destination)
            }
            invoke.resolveObject("已保存到设备")
        }
    }

    private fun copy(file: File, destination: Uri) {
        val output = resolver.openOutputStream(destination, "w") ?: error("无法写入所选位置")
        output.use { stream -> file.inputStream().use { it.copyTo(stream, 128 * 1024) } }
    }

    private fun launch(invoke: Invoke, intent: Intent, message: String) {
        activity.runOnUiThread {
            respond(invoke) {
                activity.startActivity(intent)
                invoke.resolveObject(message)
            }
        }
    }

    private fun viewIntent(file: File, type: String): Intent {
        val content = uri(file)
        return Intent(Intent.ACTION_VIEW).apply {
            setDataAndType(content, type)
            clipData = ClipData.newUri(resolver, file.name, content)
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }
    }

    private fun storedFile(path: String, allowFolder: Boolean = false): File {
        val file = File(path).canonicalFile
        val root = File(activity.filesDir, "items").canonicalPath + File.separator
        require(file.path.startsWith(root) && (file.isFile || allowFolder && file.isDirectory)) {
            "文件不存在或无法读取"
        }
        return file
    }

    private fun uri(file: File): Uri =
        FileProvider.getUriForFile(activity, activity.packageName + ".fileprovider", file)

    private fun mime(file: File): String = when (val extension = file.extension.lowercase(Locale.ROOT)) {
        "apk" -> APK_MIME
        else -> MimeTypeMap.getSingleton().getMimeTypeFromExtension(extension) ?: "application/octet-stream"
    }

    private fun worker(invoke: Invoke, work: () -> Unit) {
        thread(name = "lan-clipboard-file") { respond(invoke, work) }
    }

    private fun respond(invoke: Invoke, work: () -> Unit) {
        try { work() } catch (error: Exception) {
            invoke.reject(error.localizedMessage ?: "Android 操作未完成")
        }
    }
}
