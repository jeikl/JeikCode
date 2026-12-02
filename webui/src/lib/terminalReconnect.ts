const utf8Encoder = new TextEncoder();

export interface TerminalSyncCursor {
  epoch?: number;
  bytes: number;
  hasReceivedData: boolean;
}

export interface TerminalWsAttemptState {
  awaitingMeta: boolean;
  fallbackResetPending: boolean;
  receivedDataOnAttempt: boolean;
}

export interface ProcessedTerminalFrame {
  /** 是否需要在应用本帧前先 `term.reset()` 清屏与清历史，防止断线重连重复追加。 */
  shouldReset: boolean;
  /** 过滤掉 ConPTY 查询序列后的真实终端输出；控制帧则返回 null。 */
  output: string | null;
}

export function createTerminalSyncCursor(): TerminalSyncCursor {
  return {
    epoch: undefined,
    bytes: 0,
    hasReceivedData: false,
  };
}

export function createAttemptState(
  cursor: TerminalSyncCursor,
  isInitial: boolean,
): TerminalWsAttemptState {
  return {
    awaitingMeta: true,
    fallbackResetPending: !isInitial && cursor.hasReceivedData,
    receivedDataOnAttempt: false,
  };
}

/** 为 `/terminal/ws` 追加增量重连参数（`protocol=2` 及上次同步的 `epoch` / `since`）。 */
export function buildTerminalWsUrl(
  baseWsUrl: string,
  cursor: TerminalSyncCursor,
): string {
  const sep = baseWsUrl.includes('?') ? '&' : '?';
  let url = `${baseWsUrl}${sep}protocol=2`;
  if (cursor.epoch !== undefined) {
    url += `&epoch=${encodeURIComponent(String(cursor.epoch))}&since=${encodeURIComponent(String(cursor.bytes))}`;
  }
  return url;
}

/** 处理 `/terminal/ws` 下发帧：识别 `snapshot_meta` 控制头并维护 UTF-8 字节游标。 */
export function processTerminalFrame(
  raw: unknown,
  cursor: TerminalSyncCursor,
  attempt: TerminalWsAttemptState,
): ProcessedTerminalFrame {
  if (typeof raw !== 'string') {
    return { shouldReset: false, output: null };
  }

  if (attempt.awaitingMeta && raw.startsWith('{"type":"snapshot_meta"')) {
    try {
      const meta = JSON.parse(raw) as {
        type?: string;
        epoch?: unknown;
        reset?: unknown;
        base_offset?: unknown;
      };
      if (
        meta.type === 'snapshot_meta' &&
        typeof meta.epoch === 'number' &&
        typeof meta.base_offset === 'number'
      ) {
        attempt.awaitingMeta = false;
        attempt.fallbackResetPending = false;
        const shouldReset = Boolean(meta.reset) && cursor.hasReceivedData;
        cursor.epoch = meta.epoch;
        cursor.bytes = meta.base_offset;
        return { shouldReset, output: null };
      }
    } catch {
      // 非合法控制头时按普通终端数据继续处理
    }
  }

  attempt.awaitingMeta = false;
  const shouldReset = attempt.fallbackResetPending;
  attempt.fallbackResetPending = false;
  attempt.receivedDataOnAttempt = true;

  cursor.bytes += utf8Encoder.encode(raw).length;
  cursor.hasReceivedData = true;

  const clean = raw.includes('\x1b[') ? raw.replace(/\x1b\[\??6n/g, '') : raw;
  return { shouldReset, output: clean || null };
}
