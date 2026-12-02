import assert from 'node:assert/strict';
import { describe, it } from 'node:test';
import {
  buildTerminalWsUrl,
  createAttemptState,
  createTerminalSyncCursor,
  processTerminalFrame,
} from './terminalReconnect.ts';

describe('terminalReconnect', () => {
  it('avoids duplicating existing terminal content across idle and delta reconnects', () => {
    const cursor = createTerminalSyncCursor();

    // 1. 首次建连：未带 epoch/since
    const url1 = buildTerminalWsUrl('ws://localhost/terminal/ws?id=t1', cursor);
    assert.equal(url1, 'ws://localhost/terminal/ws?id=t1&protocol=2');

    const attempt1 = createAttemptState(cursor, true);
    const meta1 = processTerminalFrame(
      JSON.stringify({ type: 'snapshot_meta', epoch: 42, reset: false, base_offset: 0 }),
      cursor,
      attempt1,
    );
    assert.deepEqual(meta1, { shouldReset: false, output: null });

    const snap1 = processTerminalFrame('/root$:echo 123\r\n/root$:123', cursor, attempt1);
    assert.equal(snap1.shouldReset, false);
    assert.equal(snap1.output, '/root$:echo 123\r\n/root$:123');
    const savedBytes = cursor.bytes;

    // 2. 断线重连（无新输出）：带 epoch/since，后端只回 snapshot_meta，不重写历史
    const url2 = buildTerminalWsUrl('ws://localhost/terminal/ws?id=t1', cursor);
    assert.equal(
      url2,
      `ws://localhost/terminal/ws?id=t1&protocol=2&epoch=42&since=${savedBytes}`,
    );
    const attempt2 = createAttemptState(cursor, false);
    const meta2 = processTerminalFrame(
      JSON.stringify({
        type: 'snapshot_meta',
        epoch: 42,
        reset: false,
        base_offset: savedBytes,
      }),
      cursor,
      attempt2,
    );
    assert.deepEqual(meta2, { shouldReset: false, output: null });
    assert.equal(cursor.bytes, savedBytes);

    // 3. 断线重连且期间新增中文输出：按 UTF-8 字节精准推进，仅追加增量
    const attempt3 = createAttemptState(cursor, false);
    processTerminalFrame(
      JSON.stringify({
        type: 'snapshot_meta',
        epoch: 42,
        reset: false,
        base_offset: savedBytes,
      }),
      cursor,
      attempt3,
    );
    const delta = processTerminalFrame('\r\n完成✓', cursor, attempt3);
    assert.equal(delta.shouldReset, false);
    assert.equal(delta.output, '\r\n完成✓');
    assert.equal(cursor.bytes, savedBytes + new TextEncoder().encode('\r\n完成✓').length);
  });

  it('resets existing terminal before writing full snapshot on rollover, restart, or legacy server', () => {
    const cursor = createTerminalSyncCursor();
    const attempt1 = createAttemptState(cursor, true);
    processTerminalFrame(
      JSON.stringify({ type: 'snapshot_meta', epoch: 10, reset: false, base_offset: 0 }),
      cursor,
      attempt1,
    );
    processTerminalFrame('/root$:echo 123\r\n', cursor, attempt1);

    // 服务端返回 reset=true（缓冲区环回或 PTY 重启）
    const attempt2 = createAttemptState(cursor, false);
    const metaReset = processTerminalFrame(
      JSON.stringify({ type: 'snapshot_meta', epoch: 11, reset: true, base_offset: 0 }),
      cursor,
      attempt2,
    );
    assert.deepEqual(metaReset, { shouldReset: true, output: null });
    const fullAfterReset = processTerminalFrame('/root$:echo 123\r\n', cursor, attempt2);
    assert.deepEqual(fullAfterReset, { shouldReset: false, output: '/root$:echo 123\r\n' });

    // 旧版/mock 服务端不发 snapshot_meta 直接重放全量：兜底在首帧触发 reset
    const attempt3 = createAttemptState(cursor, false);
    const legacyReplay = processTerminalFrame('/root$:echo 123\r\n', cursor, attempt3);
    assert.deepEqual(legacyReplay, { shouldReset: true, output: '/root$:echo 123\r\n' });
    const legacyLive = processTerminalFrame('next\r\n', cursor, attempt3);
    assert.deepEqual(legacyLive, { shouldReset: false, output: 'next\r\n' });
  });
});
