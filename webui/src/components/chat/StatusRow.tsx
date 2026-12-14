import { useT } from '../../settings';
import { formatTurnElapsed } from '../../lib/turnTimer';
import { ElapsedBadge } from './ElapsedBadge';
import { LiveElapsedText } from './LiveElapsedText';

export function StatusRow({
  mode,
  liveAnchorMs,
  livePausedAtMs,
  livePausedOffsetMs,
  liveElapsedMs,
}: {
  mode: 'working' | 'compacting';
  liveAnchorMs?: number;
  livePausedAtMs?: number | null;
  livePausedOffsetMs?: number;
  liveElapsedMs?: number;
}) {
  const t = useT();
  return (
    <div class="compacting-status" role="status" aria-live="polite">
      <span class="codex-shimmer-status">
        {mode === 'compacting' ? t('chat.statusCompacting') : t('chat.statusWorking')}
      </span>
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
