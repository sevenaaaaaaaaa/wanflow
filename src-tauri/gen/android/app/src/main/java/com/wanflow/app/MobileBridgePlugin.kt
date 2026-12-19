package com.wanflow.app

import android.app.Activity
import android.net.Uri
import android.provider.OpenableColumns
import androidx.core.view.WindowCompat
import app.tauri.Logger
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSArray
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.File
import java.io.FileOutputStream

@InvokeArg
class CopyUrisArgs {
  lateinit var uris: Array<String>
  lateinit var destDir: String
}

@InvokeArg
class SystemBarsArgs {
  var dark: Boolean = false
}

/**
 * 把系统选择器返回的 content:// URI 复制到 App 私有导入目录。
 * 只读打开 URI，不修改相册里的原文件。
 */
@TauriPlugin
class MobileBridgePlugin(private val activity: Activity) : Plugin(activity) {
  /** 顶栏延伸到状态栏下方后，系统栏图标要跟随应用主题明暗切换。 */
  @Command
  fun setSystemBars(invoke: Invoke) {
    val args = invoke.parseArgs(SystemBarsArgs::class.java)
    activity.runOnUiThread {
      try {
        val controller = WindowCompat.getInsetsController(activity.window, activity.window.decorView)
        controller.isAppearanceLightStatusBars = !args.dark
        controller.isAppearanceLightNavigationBars = !args.dark
        invoke.resolve()
      } catch (e: Exception) {
        invoke.reject(e.message ?: "设置系统栏样式失败")
      }
    }
  }

  @Command
  fun copyUris(invoke: Invoke) {
    val args = invoke.parseArgs(CopyUrisArgs::class.java)
    Thread {
      try {
        val dest = File(args.destDir)
        if (!dest.exists() && !dest.mkdirs()) {
          throw IllegalStateException("无法创建导入目录：${args.destDir}")
        }
        val copied = ArrayList<String>()
        val errors = ArrayList<String>()
        for (uriStr in args.uris) {
          try {
            val uri = Uri.parse(uriStr)
            val picked = queryPickedMeta(uri)
            val baseName = picked.name ?: uri.lastPathSegment ?: "media"
            val name = sanitize(ensureExtension(baseName, uri))
            val target = uniqueFile(dest, name)
            val input = activity.contentResolver.openInputStream(uri)
              ?: throw IllegalStateException("无法打开文件流")
            input.use { inp ->
              FileOutputStream(target).use { out -> inp.copyTo(out) }
            }
            // 保留相册记录时间，避免导入后视频/无 EXIF 图片全部落到「导入当天」
            picked.modifiedMs?.let { target.setLastModified(it) }
            copied.add(target.absolutePath)
          } catch (e: Exception) {
            Logger.error("WanFlow", "复制失败 $uriStr", e)
            errors.add("$uriStr: ${e.message ?: "未知错误"}")
          }
        }
        val result = JSObject()
        result.put("files", JSArray.from(copied.toTypedArray()))
        result.put("errors", JSArray.from(errors.toTypedArray()))
        activity.runOnUiThread { invoke.resolve(result) }
      } catch (e: Exception) {
        val message = e.message ?: "复制失败"
        activity.runOnUiThread { invoke.reject(message) }
      }
    }.start()
  }

  private fun ensureExtension(name: String, uri: Uri): String {
    if (name.substringAfterLast('.', "").isNotEmpty()) return name
    val mime = activity.contentResolver.getType(uri) ?: return name
    val ext = android.webkit.MimeTypeMap.getSingleton().getExtensionFromMimeType(mime) ?: return name
    return "$name.$ext"
  }

  private data class PickedMeta(val name: String?, val modifiedMs: Long?)

  /**
   * 读取系统选择器 URI 暴露的显示名与拍摄/修改时间。
   * Android Photo Picker 的 picker_get_content 会返回 id 形式的别名与 datetaken；
   * 普通 DocumentsProvider 则给真实文件名，两种都兼容。
   */
  private fun queryPickedMeta(uri: Uri): PickedMeta {
    try {
      activity.contentResolver.query(uri, null, null, null, null)?.use { cursor ->
        if (cursor.moveToFirst()) {
          val name = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
            .takeIf { it >= 0 && !cursor.isNull(it) }?.let { cursor.getString(it) }
          val taken = cursor.getColumnIndex("datetaken")
            .takeIf { it >= 0 && !cursor.isNull(it) }?.let { cursor.getLong(it) }
          val modified = cursor.getColumnIndex("date_modified")
            .takeIf { it >= 0 && !cursor.isNull(it) }?.let { cursor.getLong(it) }
          val added = cursor.getColumnIndex("date_added")
            .takeIf { it >= 0 && !cursor.isNull(it) }?.let { cursor.getLong(it) }
          val ms = taken?.takeIf { it > 0 }
            ?: modified?.takeIf { it > 0 }?.times(1000L)
            ?: added?.takeIf { it > 0 }?.times(1000L)
          return PickedMeta(name, ms)
        }
      }
    } catch (e: Exception) {
      Logger.error("WanFlow", "查询 URI 元数据失败 $uri", e)
    }
    // 有些 provider 拒绝空投影，退回只查显示名。
    var name: String? = null
    try {
      activity.contentResolver.query(
        uri,
        arrayOf(OpenableColumns.DISPLAY_NAME),
        null,
        null,
        null,
      )?.use { cursor ->
        if (cursor.moveToFirst()) {
          val idx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
          if (idx >= 0 && !cursor.isNull(idx)) name = cursor.getString(idx)
        }
      }
    } catch (e: Exception) {
      Logger.error("WanFlow", "查询 URI 显示名失败 $uri", e)
    }
    return PickedMeta(name, null)
  }

  private fun sanitize(raw: String): String {
    val base = raw.substringAfterLast('/').substringAfterLast('\\').trim()
    val cleaned = base
      .map { ch ->
        if (ch.code < 0x20 || ch in "/\\:*?\"<>|") '_' else ch
      }
      .joinToString("")
      .trim('.')
      .trim()
    if (cleaned.isEmpty()) return "media"
    return if (cleaned.length <= 180) cleaned else cleaned.substring(0, 180)
  }

  private fun uniqueFile(dir: File, name: String): File {
    val first = File(dir, name)
    if (!first.exists()) return first
    val dot = name.lastIndexOf('.')
    val stem = if (dot > 0) name.substring(0, dot) else name
    val ext = if (dot > 0) name.substring(dot) else ""
    var i = 1
    while (i < 100000) {
      val cand = File(dir, "$stem-$i$ext")
      if (!cand.exists()) return cand
      i++
    }
    return File(dir, "$stem-${System.nanoTime()}$ext")
  }
}
