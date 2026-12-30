package com.jeikcode.mobile

import android.annotation.SuppressLint
import android.app.DownloadManager
import android.content.Intent
import android.graphics.Color
import android.net.Uri
import android.net.http.SslError
import android.os.Bundle
import android.os.Environment
import android.view.View
import android.webkit.CookieManager
import android.webkit.SslErrorHandler
import android.webkit.URLUtil
import android.webkit.ValueCallback
import android.webkit.WebChromeClient
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.Toast
import androidx.activity.OnBackPressedCallback
import androidx.activity.result.contract.ActivityResultContracts
import androidx.appcompat.app.AppCompatActivity
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import com.google.android.material.dialog.MaterialAlertDialogBuilder
import com.jeikcode.mobile.databinding.ActivityWebviewBinding

class WebViewActivity : AppCompatActivity() {
    private lateinit var binding: ActivityWebviewBinding
    private lateinit var baseUrl: String
    private var pendingToken: String? = null
    private var filePathCallback: ValueCallback<Array<Uri>>? = null

    private val fileChooserLauncher = registerForActivityResult(
        ActivityResultContracts.StartActivityForResult(),
    ) { result ->
        val callback = filePathCallback ?: return@registerForActivityResult
        filePathCallback = null
        val data = result.data
        val uris = if (result.resultCode == RESULT_OK && data != null) {
            val clipData = data.clipData
            when {
                clipData != null && clipData.itemCount > 0 -> Array(clipData.itemCount) { i ->
                    clipData.getItemAt(i).uri
                }
                data.data != null -> arrayOf(data.data!!)
                else -> null
            }
        } else {
            null
        }
        callback.onReceiveValue(uris)
    }

    @SuppressLint("SetJavaScriptEnabled")
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        binding = ActivityWebviewBinding.inflate(layoutInflater)
        setContentView(binding.root)

        val resolved = intent.getStringExtra(EXTRA_BASE_URL)?.let(HostModels::normalizeServerUrl)
        if (resolved == null) {
            finish()
            return
        }
        baseUrl = resolved
        pendingToken = intent.getStringExtra(EXTRA_TOKEN)?.takeIf { it.isNotBlank() }

        WindowCompat.setDecorFitsSystemWindows(window, false)
        ViewCompat.setOnApplyWindowInsetsListener(binding.webRoot) { view, insets ->
            val bars = insets.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.ime())
            view.setPadding(bars.left, bars.top, bars.right, bars.bottom)
            insets
        }
        applySystemBarTheme(isLight = false)

        configureWebView()
        binding.retryButton.setOnClickListener {
            hideError()
            binding.webView.loadUrl(baseUrl)
        }
        binding.switchHostButton.setOnClickListener {
            openConnectScreen()
        }

        onBackPressedDispatcher.addCallback(
            this,
            object : OnBackPressedCallback(true) {
                override fun handleOnBackPressed() {
                    if (binding.errorOverlay.visibility == View.GONE && binding.webView.canGoBack()) {
                        binding.webView.goBack()
                    } else {
                        showSessionMenu()
                    }
                }
            },
        )

        val entryUrl = HostModels.buildEntryUrl(baseUrl, pendingToken)
        binding.webView.loadUrl(entryUrl)
    }

    override fun onPause() {
        CookieManager.getInstance().flush()
        super.onPause()
    }

    override fun onStop() {
        CookieManager.getInstance().flush()
        super.onStop()
    }

    override fun onDestroy() {
        filePathCallback?.onReceiveValue(null)
        filePathCallback = null
        binding.webView.stopLoading()
        binding.webView.destroy()
        super.onDestroy()
    }

    @SuppressLint("SetJavaScriptEnabled")
    private fun configureWebView() {
        val cookieManager = CookieManager.getInstance()
        cookieManager.setAcceptCookie(true)
        cookieManager.setAcceptThirdPartyCookies(binding.webView, false)

        binding.webView.settings.apply {
            javaScriptEnabled = true
            domStorageEnabled = true
            databaseEnabled = true
            allowFileAccess = false
            allowContentAccess = true
            mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
            setSupportMultipleWindows(false)
            loadWithOverviewMode = true
            useWideViewPort = true
            mediaPlaybackRequiresUserGesture = false
            cacheMode = WebSettings.LOAD_DEFAULT
        }

        binding.webView.webChromeClient = object : WebChromeClient() {
            override fun onProgressChanged(view: WebView?, newProgress: Int) {
                binding.progressBar.visibility = if (newProgress in 1..99) View.VISIBLE else View.GONE
                binding.progressBar.progress = newProgress
            }

            override fun onShowFileChooser(
                webView: WebView?,
                callback: ValueCallback<Array<Uri>>?,
                fileChooserParams: FileChooserParams?,
            ): Boolean {
                filePathCallback?.onReceiveValue(null)
                filePathCallback = callback
                return try {
                    val chooserIntent = fileChooserParams?.createIntent()
                        ?: Intent(Intent.ACTION_GET_CONTENT).apply {
                            addCategory(Intent.CATEGORY_OPENABLE)
                            type = "*/*"
                        }
                    fileChooserLauncher.launch(chooserIntent)
                    true
                } catch (_: Exception) {
                    filePathCallback?.onReceiveValue(null)
                    filePathCallback = null
                    Toast.makeText(this@WebViewActivity, R.string.btn_file_chooser_error, Toast.LENGTH_SHORT).show()
                    false
                }
            }
        }

        binding.webView.webViewClient = object : WebViewClient() {
            override fun shouldOverrideUrlLoading(view: WebView?, request: WebResourceRequest?): Boolean {
                val target = request?.url ?: return true
                val scheme = target.scheme?.lowercase() ?: return true
                if (scheme != "http" && scheme != "https") {
                    return true
                }
                if (HostModels.isSameOrigin(target.toString(), baseUrl)) {
                    return false
                }
                runCatching {
                    startActivity(Intent(Intent.ACTION_VIEW, target))
                }
                return true
            }

            override fun onPageFinished(view: WebView?, url: String?) {
                super.onPageFinished(view, url)
                // Clear token from intent memory once the server has received it and issued a session cookie
                if (pendingToken != null) {
                    pendingToken = null
                    intent.removeExtra(EXTRA_TOKEN)
                }
                CookieManager.getInstance().flush()
                syncThemeFromPage()
            }

            override fun onReceivedError(
                view: WebView?,
                request: WebResourceRequest?,
                error: WebResourceError?,
            ) {
                super.onReceivedError(view, request, error)
                if (request?.isForMainFrame == true) {
                    showError(error?.description?.toString() ?: getString(R.string.error_load_title))
                }
            }

            override fun onReceivedHttpError(
                view: WebView?,
                request: WebResourceRequest?,
                errorResponse: WebResourceResponse?,
            ) {
                super.onReceivedHttpError(view, request, errorResponse)
                if (request?.isForMainFrame == true &&
                    (errorResponse?.statusCode == 401 || errorResponse?.statusCode == 403)
                ) {
                    showError(getString(R.string.error_auth_message))
                }
            }

            override fun onReceivedSslError(
                view: WebView?,
                handler: SslErrorHandler?,
                error: SslError?,
            ) {
                handler?.cancel()
                showError(getString(R.string.ssl_error_message))
                MaterialAlertDialogBuilder(this@WebViewActivity)
                    .setTitle(R.string.ssl_error_title)
                    .setMessage(R.string.ssl_error_message)
                    .setPositiveButton(R.string.action_ok, null)
                    .show()
            }
        }

        binding.webView.setDownloadListener { url, userAgent, contentDisposition, mimetype, _ ->
            handleDownload(url, userAgent, contentDisposition, mimetype)
        }
    }

    private fun handleDownload(
        url: String,
        userAgent: String,
        contentDisposition: String,
        mimetype: String,
    ) {
        val uri = runCatching { Uri.parse(url) }.getOrNull() ?: return
        val scheme = uri.scheme?.lowercase()
        if (scheme != "http" && scheme != "https") {
            Toast.makeText(this, R.string.toast_download_failed, Toast.LENGTH_SHORT).show()
            return
        }
        try {
            val fileName = URLUtil.guessFileName(url, contentDisposition, mimetype)
            val request = DownloadManager.Request(uri).apply {
                setMimeType(mimetype)
                addRequestHeader("User-Agent", userAgent)
                CookieManager.getInstance().getCookie(url)?.let { cookie ->
                    addRequestHeader("Cookie", cookie)
                }
                setTitle(fileName)
                setNotificationVisibility(DownloadManager.Request.VISIBILITY_VISIBLE_NOTIFY_COMPLETED)
                setDestinationInExternalPublicDir(Environment.DIRECTORY_DOWNLOADS, fileName)
            }
            val dm = getSystemService(DOWNLOAD_SERVICE) as DownloadManager
            dm.enqueue(request)
            Toast.makeText(this, R.string.toast_download_started, Toast.LENGTH_SHORT).show()
        } catch (_: Exception) {
            Toast.makeText(this, R.string.toast_download_failed, Toast.LENGTH_SHORT).show()
        }
    }

    private fun syncThemeFromPage() {
        binding.webView.evaluateJavascript(
            "(document.documentElement && document.documentElement.getAttribute('data-theme')) || ''",
        ) { raw ->
            val value = raw?.trim('"')?.lowercase()
            if (value == "light") {
                applySystemBarTheme(isLight = true)
            } else if (value == "dark") {
                applySystemBarTheme(isLight = false)
            }
        }
    }

    private fun applySystemBarTheme(isLight: Boolean) {
        val color = Color.parseColor(if (isLight) "#ebedf0" else "#1b1c1e")
        window.statusBarColor = color
        window.navigationBarColor = color
        val controller = WindowInsetsControllerCompat(window, window.decorView)
        controller.isAppearanceLightStatusBars = isLight
        controller.isAppearanceLightNavigationBars = isLight
    }

    private fun showError(message: String) {
        binding.errorMessage.text = message
        binding.errorOverlay.visibility = View.VISIBLE
    }

    private fun hideError() {
        binding.errorOverlay.visibility = View.GONE
    }

    private fun showSessionMenu() {
        val items = arrayOf(
            getString(R.string.menu_reload),
            getString(R.string.menu_switch_host),
            getString(R.string.menu_clear_session),
            getString(R.string.menu_exit),
        )
        MaterialAlertDialogBuilder(this)
            .setTitle(R.string.menu_title)
            .setItems(items) { _, which ->
                when (which) {
                    0 -> {
                        hideError()
                        binding.webView.reload()
                    }
                    1 -> openConnectScreen()
                    2 -> {
                        CookieManager.getInstance().removeAllCookies {
                            CookieManager.getInstance().flush()
                            runOnUiThread { openConnectScreen() }
                        }
                    }
                    3 -> finishAffinity()
                }
            }
            .show()
    }

    private fun openConnectScreen() {
        val intent = Intent(this, ConnectActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP)
            .putExtra(ConnectActivity.EXTRA_PREFILL_URL, baseUrl)
        startActivity(intent)
        finish()
    }

    companion object {
        const val EXTRA_BASE_URL = "base_url"
        const val EXTRA_TOKEN = "token"
    }
}
