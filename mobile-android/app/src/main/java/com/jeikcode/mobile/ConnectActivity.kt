package com.jeikcode.mobile

import android.content.Intent
import android.content.res.Configuration
import android.os.Bundle
import android.view.LayoutInflater
import android.view.View
import android.widget.Toast
import androidx.appcompat.app.AppCompatActivity
import androidx.core.content.ContextCompat
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import com.google.android.material.dialog.MaterialAlertDialogBuilder
import com.jeikcode.mobile.databinding.ActivityConnectBinding
import com.jeikcode.mobile.databinding.ItemSavedHostBinding
import com.journeyapps.barcodescanner.ScanContract
import com.journeyapps.barcodescanner.ScanOptions
import java.net.URI

class ConnectActivity : AppCompatActivity() {
    private lateinit var binding: ActivityConnectBinding
    private lateinit var hostStore: HostStore

    private val qrLauncher = registerForActivityResult(ScanContract()) { result ->
        val raw = result.contents ?: return@registerForActivityResult
        val parsed = HostModels.parseQrPayload(raw)
        if (parsed == null) {
            Toast.makeText(this, R.string.error_qr_invalid, Toast.LENGTH_SHORT).show()
            return@registerForActivityResult
        }
        binding.urlInputLayout.error = null
        binding.urlInput.setText(parsed.baseUrl)
        if (!parsed.token.isNullOrBlank()) {
            binding.tokenInput.setText(parsed.token)
        }
        Toast.makeText(this, R.string.toast_qr_filled, Toast.LENGTH_SHORT).show()
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        binding = ActivityConnectBinding.inflate(layoutInflater)
        setContentView(binding.root)
        hostStore = HostStore(this)

        setupSystemBars()
        applyInsets()

        val prefillUrl = intent.getStringExtra(EXTRA_PREFILL_URL)
        if (!prefillUrl.isNullOrBlank()) {
            binding.urlInput.setText(prefillUrl)
        }

        binding.connectButton.setOnClickListener { handleConnectClick() }
        binding.scanQrButton.setOnClickListener {
            val options = ScanOptions()
                .setPrompt(getString(R.string.qr_prompt))
                .setBeepEnabled(false)
                .setOrientationLocked(false)
                .setDesiredBarcodeFormats(ScanOptions.QR_CODE)
            qrLauncher.launch(options)
        }
    }

    override fun onResume() {
        super.onResume()
        renderSavedHosts()
    }

    private fun setupSystemBars() {
        WindowCompat.setDecorFitsSystemWindows(window, false)
        val isNight = (resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK) ==
            Configuration.UI_MODE_NIGHT_YES
        val bg = ContextCompat.getColor(this, R.color.jc_bg)
        window.statusBarColor = bg
        window.navigationBarColor = bg
        val controller = WindowInsetsControllerCompat(window, window.decorView)
        controller.isAppearanceLightStatusBars = !isNight
        controller.isAppearanceLightNavigationBars = !isNight
    }

    private fun applyInsets() {
        ViewCompat.setOnApplyWindowInsetsListener(binding.connectRoot) { view, insets ->
            val bars = insets.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.ime())
            view.setPadding(bars.left, bars.top, bars.right, bars.bottom)
            insets
        }
    }

    private fun handleConnectClick() {
        val rawUrl = binding.urlInput.text?.toString().orEmpty()
        val parsed = HostModels.splitUrlAndToken(rawUrl)
        if (parsed == null) {
            binding.urlInputLayout.error = getString(R.string.error_invalid_url)
            return
        }
        binding.urlInputLayout.error = null
        val inputToken = binding.tokenInput.text?.toString()?.trim()?.takeIf { it.isNotEmpty() }
        val finalToken = inputToken ?: parsed.token
        val alias = binding.aliasInput.text?.toString()?.trim()?.takeIf { it.isNotEmpty() }
        confirmAndOpen(parsed.baseUrl, finalToken, alias)
    }

    private fun confirmAndOpen(baseUrl: String, token: String?, alias: String?) {
        val uri = runCatching { URI(baseUrl) }.getOrNull()
        val isPublicHttp = uri != null &&
            uri.scheme.equals("http", ignoreCase = true) &&
            !HostModels.isPrivateOrLocalHost(uri.host.orEmpty())
        if (isPublicHttp) {
            MaterialAlertDialogBuilder(this)
                .setTitle(R.string.http_warning_title)
                .setMessage(R.string.http_warning_message)
                .setNegativeButton(R.string.action_cancel, null)
                .setPositiveButton(R.string.action_continue) { _, _ ->
                    launchHost(baseUrl, token, alias)
                }
                .show()
            return
        }
        launchHost(baseUrl, token, alias)
    }

    private fun launchHost(baseUrl: String, token: String?, alias: String?) {
        hostStore.upsertHost(baseUrl, alias)
        val intent = Intent(this, WebViewActivity::class.java)
            .putExtra(WebViewActivity.EXTRA_BASE_URL, baseUrl)
        if (!token.isNullOrBlank()) {
            intent.putExtra(WebViewActivity.EXTRA_TOKEN, token)
        }
        binding.tokenInput.setText("")
        startActivity(intent)
    }

    private fun renderSavedHosts() {
        val hosts = hostStore.listHosts()
        binding.savedHostsContainer.removeAllViews()
        binding.emptyHostsText.visibility = if (hosts.isEmpty()) View.VISIBLE else View.GONE
        val inflater = LayoutInflater.from(this)
        for (host in hosts) {
            val row = ItemSavedHostBinding.inflate(inflater, binding.savedHostsContainer, false)
            row.hostLabel.text = host.label
            row.hostUrl.text = host.url
            row.root.setOnClickListener {
                confirmAndOpen(host.url, null, host.label)
            }
            row.deleteHostButton.setOnClickListener {
                hostStore.deleteHost(host.id)
                renderSavedHosts()
            }
            binding.savedHostsContainer.addView(row.root)
        }
    }

    companion object {
        const val EXTRA_PREFILL_URL = "prefill_url"
    }
}
