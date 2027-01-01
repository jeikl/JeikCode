// Minimal passthrough Service Worker to enable PWA installation on Android/iOS.
// Never cache API calls, SSE streams, auth cookies, or ?token= handoff navigations.
self.addEventListener('install', () => {
  self.skipWaiting();
});

self.addEventListener('activate', (event) => {
  event.waitUntil(self.clients.claim());
});

self.addEventListener('fetch', () => {
  // Intentionally delegate every request straight to the browser network stack.
});
