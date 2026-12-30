import { render } from 'preact';
import { ErrorBoundary } from './components/ErrorBoundary';
import { App } from './app';
import { AuthExpiredDialog } from './components/AuthExpiredDialog';
import { SettingsProvider } from './settings';
import { ensureRandomUUIDPolyfill } from './lib/randomId';
import { initPageZoom, initEditorFontSize } from './lib/pageZoom';
import { installViewportSync } from './lib/viewport';
import { installNativeContextMenuSuppression } from './lib/nativeContextMenu';
import { autoStartPerfMonitorIfFlagged, registerPerfCacheStats } from './lib/perfMonitor';
import { getSessionCacheStats } from './lib/sessionCache';
// Bundled UI sans, monospace, and landing serif (offline-ready, crisp lowercase Latin).
import '@fontsource-variable/geist';
import '@fontsource-variable/geist-mono';
import '@fontsource/source-serif-4/400.css';
import '@fontsource/source-serif-4/500.css';
import './styles/theme.css';
import './styles/app.css';
import './index.css';
import 'katex/dist/katex.min.css';

// 禁用浏览器默认的历史滚动恢复，避免刷新时与聊天时间线底部粘性定位冲突产生跳变
if (typeof window !== 'undefined' && 'scrollRestoration' in window.history) {
  window.history.scrollRestoration = 'manual';
}

// 当服务端发版重启导致异地旧标签页请求的异步 chunk hash 失效时，自动刷新页面拉取最新资源
if (typeof window !== 'undefined') {
  window.addEventListener('vite:preloadError', () => {
    window.location.reload();
  });

  // Preact Suspense 用“抛出 Promise”作为控制流。若 lazy 组件在边界重试时
  // 再次抛出 pending Promise，浏览器会把它记为 unhandled rejection；它既不是
  // Error 也不是业务失败。这里只吞掉 Promise 类型的原因，真实 chunk 加载错误
  // （Error）仍然会走上面的 vite:preloadError。
  window.addEventListener('unhandledrejection', (event) => {
    if (event.reason instanceof Promise) event.preventDefault();
  });
}

// http://LAN-IP (jeikcode serve remote clients) is not a secure context —
// crypto.randomUUID is missing there. Polyfill before any component mounts.
ensureRandomUUIDPolyfill();

// 初始化类似 Chrome 的页面缩放（Ctrl + 滚轮 / 快捷键）
initPageZoom();
// 初始化代码编辑/预览全局字号
initEditorFontSize();
// 同步移动端可视视口：软键盘收起后不残留底部黑边 / 顶部裁切
installViewportSync();
// 禁用桌面 WebView 与浏览器原生右键菜单（保留自定义菜单及输入框原生编辑菜单）
installNativeContextMenuSuppression();
registerPerfCacheStats('session_cache', getSessionCacheStats);
autoStartPerfMonitorIfFlagged();

// 仅在生产环境的安全浏览器上下文注册极简 Service Worker（启用 PWA 安装），
// 跳过桌面 Tauri 壳与本地开发服务器，避免干扰 HMR 或桌面内嵌页面。
if (
  import.meta.env.PROD &&
  typeof window !== 'undefined' &&
  'serviceWorker' in navigator &&
  window.isSecureContext &&
  !(window as { __TAURI__?: unknown; __TAURI_INTERNALS__?: unknown }).__TAURI__ &&
  !(window as { __TAURI__?: unknown; __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__
) {
  window.addEventListener('load', () => {
    void navigator.serviceWorker.register('./sw.js', { scope: './' }).catch(() => {});
  });
}

render(
  <ErrorBoundary scope="app">
    <SettingsProvider>
      <App />
      <AuthExpiredDialog />
    </SettingsProvider>
  </ErrorBoundary>,
  document.getElementById('app')!,
);
