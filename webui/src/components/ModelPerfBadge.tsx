import { useEffect, useState } from 'preact/hooks';
import { modelPerfStore } from '../lib/modelPerfStore';

/** 输入框与 Preview 头部共用的模型性能指标。 */
export function ModelPerfBadge({ sessionId }: { sessionId: string | null | undefined }) {
  const [, setVersion] = useState(0);
  useEffect(
    () => modelPerfStore.subscribe(sessionId, () => setVersion((value) => value + 1)),
    [sessionId],
  );
  const metrics = modelPerfStore.getSnapshot(sessionId);
  const ttft =
    metrics.ttftMs == null || !Number.isFinite(metrics.ttftMs)
      ? '—'
      : `${(Math.max(0, metrics.ttftMs) / 1000).toFixed(2)} s`;
  const rate =
    metrics.tps == null || !Number.isFinite(metrics.tps)
      ? '—'
      : `${Math.max(0, Math.round(metrics.tps))} tok/s`;

  if (!sessionId) return null;

  return (
    <span class="model-perf-badge">
      <span class="model-perf-label">TTFT&nbsp;:</span>
      <span class="model-perf-value">{ttft}</span>
      <span class="model-perf-sep">|</span>
      <span class="model-perf-value">{rate}</span>
    </span>
  );
}
