// Tauri 原生桌面壳 Token 信任与免 TTL 续期桥接。
// 严格仅以原生窗口注入的 `invoke` 作为桌面壳身份依据，绝不信任 `?desktop=1` 等可伪造参数。

export interface DesktopTokenStatus {
  token: string | null;
  locked: boolean;
  reason: string | null;
}

type TauriInvoke = <T = unknown>(cmd: string, args?: Record<string, unknown>) => Promise<T>;

function getTauriInvoke(): TauriInvoke | null {
  if (typeof window === 'undefined') return null;
  const win = window as unknown as {
    __TAURI__?: { core?: { invoke?: TauriInvoke } };
    __TAURI_INTERNALS__?: { invoke?: TauriInvoke };
  };
  const fn = win.__TAURI__?.core?.invoke ?? win.__TAURI_INTERNALS__?.invoke;
  return typeof fn === 'function' ? fn : null;
}

/** 仅在真正的 Tauri 桌面壳 WebView 内返回 true；外部浏览器/反代始终返回 false。 */
export function isDesktopShell(): boolean {
  return getTauriInvoke() !== null;
}

export async function getDesktopTrustedToken(): Promise<DesktopTokenStatus | null> {
  const invoke = getTauriInvoke();
  if (!invoke) return null;
  try {
    return await invoke<DesktopTokenStatus>('desktop_get_trusted_token');
  } catch {
    return null;
  }
}

export async function prepareDesktopTokenTrust(token: string): Promise<boolean> {
  const invoke = getTauriInvoke();
  if (!invoke) return false;
  try {
    await invoke('desktop_prepare_token_trust', { token });
    return true;
  } catch {
    return false;
  }
}

export async function commitDesktopTokenTrust(token: string): Promise<boolean> {
  const invoke = getTauriInvoke();
  if (!invoke) return false;
  try {
    await invoke('desktop_commit_token_trust', { token });
    return true;
  } catch {
    return false;
  }
}

export async function revertDesktopTokenTrust(): Promise<void> {
  const invoke = getTauriInvoke();
  if (!invoke) return;
  try {
    await invoke('desktop_revert_token_trust');
  } catch {
    /* ignore cleanup failure */
  }
}
