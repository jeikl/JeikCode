import { useEffect, useRef, useState } from 'preact/hooks';
import { fetchGitCommitDetail, fetchGitFileDiff, type GitCommitFile } from '../api';
import { useT } from '../settings';
import { DiffViewer } from './DiffViewer';

export function CommitDiffViewer({ hash, cwd }: { hash: string; cwd?: string }) {
  const t = useT();
  const [files, setFiles] = useState<GitCommitFile[] | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const [diff, setDiff] = useState<string | null>(null);
  const [detailError, setDetailError] = useState('');
  const [diffError, setDiffError] = useState('');
  const [detailAttempt, retryDetail] = useState(0);
  const [diffAttempt, retryDiff] = useState(0);
  const [fileWidth, setFileWidth] = useState(260);
  const layoutRef = useRef<HTMLDivElement>(null);
  const dragRef = useRef<{ pointerId: number; startX: number; startWidth: number } | null>(null);

  const resizeFiles = (width: number) => {
    const available = layoutRef.current?.clientWidth ?? 0;
    setFileWidth(Math.max(140, Math.min(width, Math.max(140, available - 220))));
  };

  useEffect(() => {
    let cancelled = false;
    setFiles(null); setSelected(null); setDetailError('');
    fetchGitCommitDetail(hash, cwd).then((result) => {
      if (cancelled) return;
      setFiles(result.files);
      setSelected(result.files[0]?.path ?? null);
    }).catch((error) => { if (!cancelled) setDetailError(String(error?.message || error)); });
    return () => { cancelled = true; };
  }, [hash, cwd, detailAttempt]);

  useEffect(() => {
    let cancelled = false;
    setDiff(null); setDiffError('');
    if (selected !== null) {
      fetchGitFileDiff(hash, selected, cwd).then((result) => {
        if (!cancelled) setDiff(result.diff);
      }).catch((error) => { if (!cancelled) setDiffError(String(error?.message || error)); });
    }
    return () => { cancelled = true; };
  }, [hash, cwd, selected, diffAttempt]);

  return <div class="commit-diff-layout" ref={layoutRef}>
    <aside class="commit-diff-files" style={{ flexBasis: `${fileWidth}px` }} aria-label={t('commit.files')}>
      <div class="commit-diff-title">{t('commit.files')} {files ? `(${files.length})` : ''}</div>
      {files?.map((file) => <button type="button" key={file.path} class={'commit-diff-file' + (selected === file.path ? ' active' : '')} onClick={() => setSelected(file.path)} title={file.path} aria-pressed={selected === file.path}>
        <span>{file.status}</span><span class="commit-diff-path">{file.path}</span><span class="commit-diff-stats">+{file.additions} −{file.deletions}</span>
      </button>)}
    </aside>
    <div
      class="commit-diff-resizer"
      role="separator"
      aria-orientation="vertical"
      aria-label={t('panel.resizeHandle')}
      title={t('panel.resizeHandle')}
      tabIndex={0}
      onPointerDown={(event) => {
        if (event.button !== 0) return;
        const handle = event.currentTarget as HTMLElement;
        const sidebar = handle.previousElementSibling as HTMLElement;
        dragRef.current = { pointerId: event.pointerId, startX: event.clientX, startWidth: sidebar.getBoundingClientRect().width };
        handle.setPointerCapture(event.pointerId);
        event.preventDefault();
      }}
      onPointerMove={(event) => {
        const drag = dragRef.current;
        if (drag && drag.pointerId === event.pointerId) resizeFiles(drag.startWidth + event.clientX - drag.startX);
      }}
      onPointerUp={(event) => { if (dragRef.current?.pointerId === event.pointerId) dragRef.current = null; }}
      onPointerCancel={() => { dragRef.current = null; }}
      onLostPointerCapture={() => { dragRef.current = null; }}
      onKeyDown={(event) => {
        if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') return;
        event.preventDefault();
        const sidebar = (event.currentTarget as HTMLElement).previousElementSibling as HTMLElement;
        resizeFiles(sidebar.getBoundingClientRect().width + (event.key === 'ArrowRight' ? 10 : -10));
      }}
    />
    <div class="commit-diff-content">
      {detailError ? <div class="commit-diff-message" role="alert">{t('commit.detailError')}: {detailError} <button type="button" onClick={() => retryDetail((n) => n + 1)}>{t('common.retry')}</button></div>
        : !files ? <div class="commit-diff-message">{t('git.loading')}</div>
        : files.length === 0 ? <div class="commit-diff-message">{t('commit.empty')}</div>
        : diffError ? <div class="commit-diff-message" role="alert">{t('commit.diffError')}: {diffError} <button type="button" onClick={() => retryDiff((n) => n + 1)}>{t('common.retry')}</button></div>
        : diff === null ? <div class="commit-diff-message">{t('git.loading')}</div>
        : <DiffViewer diffText={diff} filePath={selected || ''} commitHash={hash} />}
    </div>
  </div>;
}
