import type { MsgKey } from '../../i18n';
import { useT } from '../../settings';
import type { ChatStatusMode } from '../../lib/compactionPhase';
import { formatTurnElapsed } from '../../lib/turnTimer';
import { ElapsedBadge } from './ElapsedBadge';
import { LiveElapsedText } from './LiveElapsedText';

export function statusLabelForMode(
  t: (key: MsgKey) => string,
  mode: ChatStatusMode,
): string {
  if (mode === 'compacting') return t('chat.statusCompacting');
  if (mode === 'sleeping') return t('chat.statusSleeping');
  return t('chat.statusWorking');
}

export function StatusRow({
  mode,
  liveAnchorMs,
  livePausedAtMs,
  livePausedOffsetMs,
  liveElapsedMs,
}: {
  mode: ChatStatusMode;
  liveAnchorMs?: number;
  livePausedAtMs?: number | null;
  livePausedOffsetMs?: number;
  liveElapsedMs?: number;
}) {
  const t = useT();
  return (
    <div class="compacting-status" role="status" aria-live="polite">
      <span class="codex-shimmer-status">{statusLabelForMode(t, mode)}</span>
      {liveAnchorMs != null ? (
        <span style={{ marginLeft: '8px' }}>
          <LiveElapsedText
            anchorMs={liveAnchorMs}
            pausedAtMs={livePausedAtMs}
            pausedOffsetMs={livePausedOffsetMs}
          />
        </span>
      ) : liveElapsedMs != null ? (
        <span class="msg-time is-live" style={{ marginLeft: '8px' }}>
          <ElapsedBadge
            ms={liveElapsedMs}
            live
            label={t('chat.turnElapsedLive', { time: formatTurnElapsed(liveElapsedMs) })}
          />
        </span>
      ) : null}
    </div>
  );
}
