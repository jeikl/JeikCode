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
      {attach.map((item) => (
        <div key={item.id} class={'input-thumb' + (item.kind === 'file' ? ' input-thumb-file' : '')}>
          {item.kind === 'image' ? (
            <MsgImage img={item.image} />
          ) : (
            <>
              <span class="input-thumb-file-icon" aria-hidden="true">file</span>
              <span class="input-thumb-file-name" title={item.name}>{item.name}</span>
            </>
          )}
          <button
            type="button"
            class="input-thumb-remove"
            disabled={disabled}
            onClick={() => onRemove(item.id)}
            title={item.kind === 'image' ? t('attach.removeImage') : t('attach.removeFile')}
            aria-label={item.kind === 'image' ? t('attach.removeImage') : t('attach.removeFile')}
          >
            ×
          </button>
        </div>
      ))}
    </div>
  );
}
