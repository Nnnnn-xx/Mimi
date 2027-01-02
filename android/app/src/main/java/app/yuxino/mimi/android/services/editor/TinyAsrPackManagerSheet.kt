package app.yuxino.mimi.android.services.editor

import android.graphics.drawable.GradientDrawable
import android.os.Handler
import android.os.Looper
import android.text.Editable
import android.text.InputType
import android.text.TextWatcher
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.TextView
import androidx.appcompat.app.AppCompatActivity
import androidx.core.content.ContextCompat
import app.yuxino.mimi.android.R
import app.yuxino.mimi.android.localization.languageDisplayName
import app.yuxino.mimi.android.provider.TinyAsrDownloadHandle
import app.yuxino.mimi.android.provider.TinyAsrErrorKind
import app.yuxino.mimi.android.provider.TinyAsrPackController
import app.yuxino.mimi.android.provider.TinyAsrPackEvent
import app.yuxino.mimi.android.provider.TinyAsrPackGroup
import app.yuxino.mimi.android.provider.TinyAsrPackView
import app.yuxino.mimi.android.provider.TinyAsrSupportSnapshot
import app.yuxino.mimi.android.provider.formatTinyAsrBytes
import app.yuxino.mimi.android.provider.groupTinyAsrPacks
import app.yuxino.mimi.android.provider.tinyAsrErrorKind
import app.yuxino.mimi.android.provider.tinyAsrPackDisplayCodes
import app.yuxino.mimi.android.provider.tinyAsrPackMatchesQuery
import app.yuxino.mimi.android.provider.tinyAsrStatusResource
import app.yuxino.mimi.android.ui.HelpUi
import com.google.android.material.bottomsheet.BottomSheetDialog
import com.google.android.material.button.MaterialButton
import com.google.android.material.textfield.TextInputEditText
import com.google.android.material.textfield.TextInputLayout
import kotlin.concurrent.thread

/** Searchable Language Pack manager shared by TinyAsr settings and the source language picker. */
internal class TinyAsrPackManagerSheet private constructor(
    private val activity: AppCompatActivity,
    private val controller: TinyAsrPackController,
    private val initialPackId: String?,
    private val editable: Boolean,
    private val onChanged: () -> Unit,
) {
    private val dialog = BottomSheetDialog(activity)
    private val download = TinyAsrDownloadHandle()
    private val rowRefs = linkedMapOf<String, RowRefs>()
    private val errors = mutableMapOf<String, String>()
    private var groups: List<TinyAsrPackGroup> = emptyList()
    private var views: Map<String, TinyAsrPackView> = emptyMap()
    private var query: String = ""
    private var downloadingPackId: String? = null
    private var dismissed = false
    private var scrolledToInitial = false
    private val handler = Handler(Looper.getMainLooper())
    private lateinit var scroll: View
    private lateinit var options: LinearLayout
    private lateinit var empty: TextView
    private val pollRunnable = object : Runnable {
        override fun run() {
            if (dismissed || activity.isDestroyed || activity.isFinishing) return
            if (!needsPolling()) return
            controller.supportAsync { result ->
                activity.runOnUiThread {
                    if (dismissed || activity.isDestroyed || activity.isFinishing || !dialog.isShowing) return@runOnUiThread
                    result.onSuccess { renderSupport(it) }.onFailure { syncPolling() }
                }
            }
        }
    }

    private data class RowRefs(
        val root: LinearLayout,
        val meta: TextView,
        val progressRow: LinearLayout,
        val progressBar: ProgressBar,
        val progressLabel: TextView,
        val host: TextView,
        val error: TextView,
        val downloadButton: MaterialButton,
        val cancelButton: MaterialButton,
        val deleteButton: MaterialButton,
    )

    fun open() {
        val content = activity.layoutInflater.inflate(R.layout.tinyasr_models_sheet, null)
        val heading = content.findViewById<LinearLayout>(R.id.tinyasr_models_heading)
        heading.addView(HelpUi.heading(
            activity,
            activity.getString(R.string.speech_tinyasr_models_title),
            activity.getString(R.string.speech_tinyasr_help),
            22f,
            "tinyasr-models-help",
        ))
        val searchContainer = content.findViewById<android.widget.FrameLayout>(R.id.tinyasr_models_search)
        val box = TextInputLayout(activity).apply {
            hint = activity.getString(R.string.speech_tinyasr_search_languages)
            isSaveEnabled = false
        }
        val search = TextInputEditText(box.context).apply {
            tag = "tinyasr-models-search"
            isSaveEnabled = false
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
            isSingleLine = true
            textSize = 16f
        }
        search.addTextChangedListener(object : TextWatcher {
            override fun beforeTextChanged(s: CharSequence?, start: Int, count: Int, after: Int) = Unit
            override fun onTextChanged(s: CharSequence?, start: Int, before: Int, count: Int) = Unit
            override fun afterTextChanged(s: Editable?) {
                query = s?.toString().orEmpty()
                if (groups.isNotEmpty()) renderList()
            }
        })
        box.addView(search, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT))
        searchContainer.addView(box, android.widget.FrameLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT,
            ViewGroup.LayoutParams.WRAP_CONTENT,
        ))
        scroll = content.findViewById(R.id.tinyasr_models_scroll)
        options = content.findViewById(R.id.tinyasr_models_options)
        empty = content.findViewById<TextView>(R.id.tinyasr_models_empty).apply {
            setText(R.string.speech_tinyasr_no_matching_languages)
        }
        dialog.setContentView(content)
        dialog.setOnDismissListener {
            dismissed = true
            handler.removeCallbacks(pollRunnable)
            download.detachView()
            if (!activity.isDestroyed) onChanged()
        }
        dialog.show()
        reloadSupport()
    }

    private fun showSupportMessage(label: Int, retry: Boolean = false) {
        empty.setText(label)
        empty.visibility = View.VISIBLE
        scroll.visibility = View.GONE
        if (retry) empty.setOnClickListener { reloadSupport() } else empty.setOnClickListener(null)
    }

    private fun reloadSupport() {
        if (dismissed || activity.isDestroyed) return
        if (groups.isEmpty()) showSupportMessage(R.string.speech_tinyasr_loading)
        controller.supportAsync { result ->
            activity.runOnUiThread {
                if (dismissed || activity.isDestroyed || activity.isFinishing || !dialog.isShowing) return@runOnUiThread
                result.onSuccess { renderSupport(it) }
                    .onFailure { if (groups.isEmpty()) showSupportMessage(R.string.speech_tinyasr_load_failed, retry = true) }
            }
        }
    }

    private fun renderSupport(snapshot: TinyAsrSupportSnapshot) {
        val updatedGroups = groupTinyAsrPacks(snapshot.languages)
        val sameGroups = updatedGroups.map { it.packId } == groups.map { it.packId }
        groups = updatedGroups
        views = updatedGroups.associate { group -> group.packId to TinyAsrPackView.from(group.first) }
        if (sameGroups && rowRefs.isNotEmpty()) refreshAllRows() else renderList()
        if (!scrolledToInitial) {
            scrolledToInitial = true
            initialPackId?.let { packId ->
                options.post {
                    if (dismissed || activity.isDestroyed) return@post
                    rowRefs[packId]?.root?.let { row -> scroll.scrollTo(0, row.top) }
                }
            }
        }
        syncPolling()
    }

    private fun needsPolling(): Boolean = views.values.any { it.downloading && it.packId != downloadingPackId }

    private fun syncPolling() {
        handler.removeCallbacks(pollRunnable)
        if (dismissed || activity.isDestroyed || activity.isFinishing || !dialog.isShowing) return
        if (needsPolling()) handler.postDelayed(pollRunnable, POLL_INTERVAL_MS)
    }

    private fun renderList() {
        rowRefs.clear()
        options.removeAllViews()
        val visible = groups.filter { tinyAsrPackMatchesQuery(it, query) { code -> languageDisplayName(activity, code) } }
        if (visible.isEmpty()) {
            empty.setText(R.string.speech_tinyasr_no_matching_languages)
            empty.setOnClickListener(null)
            empty.visibility = View.VISIBLE
            scroll.visibility = View.GONE
            return
        }
        empty.setOnClickListener(null)
        empty.visibility = View.GONE
        scroll.visibility = View.VISIBLE
        for (group in visible) {
            val refs = buildRow(group)
            rowRefs[group.packId] = refs
            bindRow(refs, group, views.getValue(group.packId))
            options.addView(refs.root, LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply { topMargin = dp(6); bottomMargin = dp(6) })
        }
    }

    private fun buildRow(group: TinyAsrPackGroup): RowRefs {
        val highlighted = initialPackId != null && group.packId == initialPackId
        val root = LinearLayout(activity).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(14), dp(12), dp(14), dp(12))
            background = GradientDrawable().apply {
                cornerRadius = dp(12).toFloat()
                setColor(ContextCompat.getColor(activity, if (highlighted) R.color.mimi_surface else R.color.mimi_bg))
                if (highlighted) setStroke(dp(1), ContextCompat.getColor(activity, R.color.mimi_border))
            }
            tag = "tinyasr-model-${group.packId}"
        }
        val title = ServiceSettingsUi.label(
            activity,
            tinyAsrPackDisplayCodes(group).joinToString(" · ") { code -> languageDisplayName(activity, code) },
            16f,
        ).apply {
            setTextColor(ContextCompat.getColor(activity, R.color.mimi_text))
            setTypeface(typeface, android.graphics.Typeface.BOLD)
        }
        root.addView(title, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT))
        val meta = ServiceSettingsUi.label(activity, "", 14f).apply {
            setTextColor(ContextCompat.getColor(activity, R.color.mimi_muted))
        }
        root.addView(meta, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT).apply {
            topMargin = dp(2)
        })
        val progressRow = LinearLayout(activity).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        val progressBar = ProgressBar(activity, null, android.R.attr.progressBarStyleHorizontal).apply {
            max = 100
        }
        progressRow.addView(progressBar, LinearLayout.LayoutParams(0, dp(8), 1f))
        val progressLabel = ServiceSettingsUi.label(activity, "", 14f).apply {
            setTextColor(ContextCompat.getColor(activity, R.color.mimi_muted))
        }
        progressRow.addView(progressLabel, LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT).apply {
            marginStart = dp(10)
        })
        root.addView(progressRow, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT).apply {
            topMargin = dp(6)
        })
        val host = ServiceSettingsUi.label(activity, "", 14f).apply {
            setTextColor(ContextCompat.getColor(activity, R.color.mimi_muted))
            visibility = View.GONE
        }
        root.addView(host, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT).apply {
            topMargin = dp(2)
        })
        val error = ServiceSettingsUi.label(activity, "", 14f).apply {
            setTextColor(ContextCompat.getColor(activity, R.color.mimi_text))
            visibility = View.GONE
        }
        root.addView(error, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT).apply {
            topMargin = dp(2)
        })
        val actions = LinearLayout(activity).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.END
        }
        fun button(label: Int, tagSuffix: String, click: () -> Unit) =
            MaterialButton(activity, null, com.google.android.material.R.attr.materialButtonOutlinedStyle).apply {
                tag = "tinyasr-model-${group.packId}-$tagSuffix"
                setText(label)
                isAllCaps = false
                isSingleLine = true
                textSize = 14f
                minHeight = dp(40)
                minimumHeight = dp(40)
                minimumWidth = 0
                setPadding(dp(14), 0, dp(14), 0)
                setOnClickListener { click() }
            }
        val downloadButton = button(R.string.speech_tinyasr_download, "download") { startDownload(group) }
        val cancelButton = button(R.string.speech_tinyasr_cancel_download, "cancel") { cancelPack(group) }
        val deleteButton = button(R.string.speech_tinyasr_delete_pack, "delete") { deletePack(group) }
        actions.addView(downloadButton)
        actions.addView(cancelButton)
        actions.addView(deleteButton)
        root.addView(actions, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT).apply {
            topMargin = dp(4)
        })
        return RowRefs(root, meta, progressRow, progressBar, progressLabel, host, error, downloadButton, cancelButton, deleteButton)
    }

    private fun bindRow(refs: RowRefs, group: TinyAsrPackGroup, view: TinyAsrPackView) {
        val statusText = activity.getString(tinyAsrStatusResource(view.status))
        refs.meta.text = "${group.packId} · ${formatTinyAsrBytes(view.packSizeBytes)} · $statusText"
        refs.progressRow.visibility = if (view.downloading) View.VISIBLE else View.GONE
        if (view.downloading) {
            refs.progressBar.progress = view.progressPercent
            refs.progressLabel.text = activity.getString(
                R.string.speech_tinyasr_progress,
                view.progressPercent,
                formatTinyAsrBytes(view.downloadedBytes),
                formatTinyAsrBytes(view.totalBytesForDisplay),
            )
        }
        val host = view.host
        refs.host.visibility = if (view.installed && !host.isNullOrBlank()) View.VISIBLE else View.GONE
        if (!host.isNullOrBlank()) refs.host.text = activity.getString(R.string.speech_tinyasr_host, host)
        val code = errors[group.packId] ?: view.error
        refs.error.visibility = if (code != null) View.VISIBLE else View.GONE
        if (code != null) refs.error.text = tinyAsrErrorText(code)
        refs.downloadButton.visibility = if (view.notInstalled) View.VISIBLE else View.GONE
        refs.downloadButton.isEnabled = editable && downloadingPackId == null
        refs.cancelButton.visibility = if (view.downloading) View.VISIBLE else View.GONE
        refs.cancelButton.isEnabled = true
        refs.deleteButton.visibility = if (view.installed) View.VISIBLE else View.GONE
        refs.deleteButton.isEnabled = editable
    }

    private fun refreshAllRows() {
        for (group in groups) {
            val refs = rowRefs[group.packId] ?: continue
            bindRow(refs, group, views[group.packId] ?: continue)
        }
    }

    private fun applyEvent(event: TinyAsrPackEvent) {
        val group = groups.firstOrNull { it.packId == event.packId } ?: return
        val view = TinyAsrPackView.from(event, group.packSizeBytes)
        views = views + (event.packId to view)
        rowRefs[event.packId]?.let { bindRow(it, group, view) }
        syncPolling()
    }

    private fun startDownload(group: TinyAsrPackGroup) {
        if (!editable || downloadingPackId != null) return
        errors.remove(group.packId)
        downloadingPackId = group.packId
        refreshAllRows()
        var attached = false
        var finished = false
        val call = controller.download(
            group.first.sourceLanguage,
            onProgress = { event ->
                activity.runOnUiThread {
                    if (activity.isDestroyed || !dialog.isShowing) return@runOnUiThread
                    if (downloadingPackId == event.packId) applyEvent(event)
                }
            },
            onFinished = { _, error ->
                activity.runOnUiThread {
                    finished = true
                    if (downloadingPackId == group.packId) downloadingPackId = null
                    if (attached) {
                        download.detachView()
                        attached = false
                    }
                    if (error != null) errors[group.packId] = error
                    onChanged()
                    if (activity.isDestroyed || !dialog.isShowing) return@runOnUiThread
                    syncPolling()
                    reloadSupport()
                    if (error != null) refreshAllRows()
                }
            },
        )
        if (!finished) {
            attached = true
            download.attach(call)
        }
        syncPolling()
    }

    private fun cancelPack(group: TinyAsrPackGroup) {
        if (download.cancel()) {
            downloadingPackId = null
            errors.remove(group.packId)
            reloadSupport()
            refreshAllRows()
            onChanged()
            return
        }
        thread(isDaemon = true) {
            val snapshot = runCatching { controller.cancel(group.packId) }.getOrNull()
            activity.runOnUiThread {
                if (activity.isDestroyed || !dialog.isShowing) return@runOnUiThread
                errors.remove(group.packId)
                if (snapshot != null) renderSupport(snapshot) else reloadSupport()
                onChanged()
            }
        }
    }

    private fun deletePack(group: TinyAsrPackGroup) {
        if (!editable) return
        thread(isDaemon = true) {
            val snapshot = runCatching { controller.delete(group.packId) }.getOrNull()
            activity.runOnUiThread {
                if (activity.isDestroyed || !dialog.isShowing) return@runOnUiThread
                errors.remove(group.packId)
                if (snapshot != null) renderSupport(snapshot) else reloadSupport()
                onChanged()
            }
        }
    }

    private fun tinyAsrErrorText(code: String): String = activity.getString(when (tinyAsrErrorKind(code)) {
        TinyAsrErrorKind.CHECKSUM -> R.string.speech_tinyasr_checksum_failed
        TinyAsrErrorKind.BUSY -> R.string.speech_tinyasr_busy
        TinyAsrErrorKind.UNSUPPORTED -> R.string.speech_tinyasr_language_unsupported
        TinyAsrErrorKind.GENERIC -> R.string.speech_tinyasr_download_failed
    })

    private fun dp(value: Int): Int = (value * activity.resources.displayMetrics.density).toInt()

    companion object {
        private const val POLL_INTERVAL_MS = 500L

        fun show(
            activity: AppCompatActivity,
            controller: TinyAsrPackController,
            initialPackId: String?,
            editable: Boolean,
            onChanged: () -> Unit,
        ) {
            TinyAsrPackManagerSheet(activity, controller, initialPackId, editable, onChanged).open()
        }
    }
}
