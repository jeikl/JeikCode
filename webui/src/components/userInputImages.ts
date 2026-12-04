import type { ImageData } from '../api';

/** Pure text insertion: an image-only paste must not replace the selection. */
export function pasteText(value: string, text: string, start: number, end: number): string {
  return text ? value.slice(0, start) + text + value.slice(end) : value;
}

/** Convert independently so a bad image does not discard the rest of a paste. */
export async function convertPastedImages(
  files: File[], maxBytes: number, convert: (file: File) => Promise<ImageData | null>,
  onError: (kind: 'large' | 'decode', file: File) => void,
): Promise<ImageData[]> {
  const images: ImageData[] = [];
  for (const file of files) {
    if (file.size > maxBytes) { onError('large', file); continue; }
    try {
      const image = await convert(file);
      if (image) images.push(image);
      else onError('decode', file);
    } catch {
      onError('decode', file);
    }
  }
  return images;
}
