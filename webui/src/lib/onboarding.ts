const DONE_KEY = 'jeikcode.onboardingDone';

export function onboardingDone(): boolean {
  try {
    return localStorage.getItem(DONE_KEY) === '1';
  } catch {
    return false;
  }
}

export function markOnboardingDone() {
  try {
    localStorage.setItem(DONE_KEY, '1');
  } catch {
    /* ignore */
  }
}

export function clearOnboardingDone() {
  try {
    localStorage.removeItem(DONE_KEY);
  } catch {
    /* ignore */
  }
}

/** 协调配置同步检查与初次安装向导弹窗时机：
 * - 若有配置差异弹窗正在展示，先让用户处理差异弹窗，完成后再按无模型状态拉起向导；
 * - 若后端本次刚完成空资产静默初始化且仍无可用模型，忽略浏览器残留的旧版完成标记并弹出向导；
 * - 对桌面壳与浏览器 WebUI 一视同仁，不再限制仅 `?desktop=1` 才能触发。 */
export function shouldOpenOnboardingAfterUpgradeCheck(opts: {
  bootstrapped?: boolean;
  shouldPrompt?: boolean;
  diffsCount?: number;
  modelsCount: number;
  done: boolean;
  handledInSession?: boolean;
}): { clearDone: boolean; openOnboarding: boolean } {
  if (opts.handledInSession || opts.modelsCount > 0) {
    return { clearDone: false, openOnboarding: false };
  }
  const hasUpgradeModal = Boolean(opts.shouldPrompt && (opts.diffsCount ?? 0) > 0);
  if (hasUpgradeModal) {
    return { clearDone: false, openOnboarding: false };
  }
  if (opts.bootstrapped) {
    return { clearDone: true, openOnboarding: true };
  }
  return { clearDone: false, openOnboarding: !opts.done };
}
