import { useT } from '../../settings';
import type { PendingAttach } from '../../lib/attachments';
import { MsgImage } from './ImageLightbox';

export function AttachmentTray({
  attach,
  onRemove,
  disabled = false,
}: {
  attach: PendingAttach[];
  onRemove: (id: string) => void;
  disabled?: boolean;
}) {
  const t = useT();
  if (attach.length === 0) return null;
  return (
    <div class="input-thumbs">
      {attach.map((item) => {
        const isDir = item.kind === 'path' && item.isDir;
        const removeTitle =
          item.kind === 'image'
            ? t('attach.removeImage')
            : isDir
              ? t('attach.removeFolder')
              : t('attach.removeFile');
        return (
          <div
            key={item.id}
            class={
              'input-thumb'
              + (item.kind === 'file' || item.kind === 'path' ? ' input-thumb-file' : '')
              + (isDir ? ' input-thumb-dir' : '')
            }
          >
            {item.kind === 'image' ? (
              <MsgImage img={item.image} />
            ) : (
              <>
                <span class="input-thumb-file-icon" aria-hidden="true">
                  {isDir ? 'dir' : 'file'}
                </span>
                <span
                  class="input-thumb-file-name"
                  title={item.kind === 'path' ? item.path : item.name}
                >
                  {item.name}
                </span>
              </>
            )}
            <button
              type="button"
              class="input-thumb-remove"
              disabled={disabled}
              onClick={() => onRemove(item.id)}
              title={removeTitle}
              aria-label={removeTitle}
            >
              ×
            </button>
          </div>
        );
      })}
    </div>
  );
}
