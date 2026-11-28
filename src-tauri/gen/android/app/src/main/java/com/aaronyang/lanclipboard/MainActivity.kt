package com.aaronyang.lanclipboard

import android.content.Intent
import android.os.Bundle
import android.view.View
import androidx.activity.enableEdgeToEdge
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import java.util.UUID

class MainActivity : TauriActivity() {
  internal val shares = ShareInbox()

  override fun onCreate(savedInstanceState: Bundle?) {
    if (savedInstanceState == null) intent?.let(shares::receive)
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
    val content = findViewById<View>(android.R.id.content)
    ViewCompat.setOnApplyWindowInsetsListener(content) { view, insets ->
      val safe = insets.getInsets(
        WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout()
          or WindowInsetsCompat.Type.ime()
      )
      view.setPadding(safe.left, safe.top, safe.right, safe.bottom)
      WindowInsetsCompat.CONSUMED
    }
    ViewCompat.requestApplyInsets(content)
  }

  override fun onNewIntent(intent: Intent) {
    super.onNewIntent(intent)
    shares.receive(intent)
  }
}

internal class ShareInbox {
  data class Entry(val id: String, val intent: Intent)

  private val pending = ArrayDeque<Entry>()
  val first: Entry? get() = pending.firstOrNull()
  var onChange: (() -> Unit)? = null

  fun receive(intent: Intent) {
    if (intent.action != Intent.ACTION_SEND && intent.action != Intent.ACTION_SEND_MULTIPLE) return
    val wasEmpty = pending.isEmpty()
    pending.addLast(Entry(UUID.randomUUID().toString(), intent))
    if (wasEmpty) onChange?.invoke()
  }

  fun finish(id: String) {
    check(first?.id == id) { "这次分享已处理" }
    pending.removeFirst()
    onChange?.invoke()
  }
}
