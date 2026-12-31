/**
 * 统一的文件与文件夹矢量图标组件（VS Code / JetBrains IDEA 风格）。
 *
 * 设计约束：
 * - 统一 16×16 viewBox，无外框白底贴纸，全部采用纯矢量几何图形（禁用 `<text>`）。
 * - 色彩通过 CSS 类 `.file-type-<kind>` 与双主题 CSS 变量驱动，深浅主题自动适配对比度。
 */

import { classifyFileIcon, type FileIconKind } from '../lib/fileIconType';

export interface FileTypeIconProps {
  name?: string;
  isDir?: boolean;
  expanded?: boolean;
  kind?: FileIconKind;
  size?: number;
  class?: string;
}

function renderIconGlyph(kind: FileIconKind) {
  switch (kind) {
    case 'folder':
      return (
        <path
          d="M1.75 4.25A1.25 1.25 0 0 1 3 3h3.2l1.35 1.5H13a1.25 1.25 0 0 1 1.25 1.25v6A1.25 1.25 0 0 1 13 13H3a1.25 1.25 0 0 1-1.25-1.25v-7.5Z"
          fill="currentColor"
          fill-opacity="0.15"
          stroke="currentColor"
          stroke-width="1.25"
          stroke-linejoin="round"
        />
      );

    case 'folder_open':
      return (
        <>
          <path
            d="M1.75 11.75v-7.5A1.25 1.25 0 0 1 3 3h3l1.3 1.4H12.5a1.2 1.2 0 0 1 1.2 1.2v1.1"
            fill="currentColor"
            fill-opacity="0.10"
            stroke="currentColor"
            stroke-width="1.2"
            stroke-linejoin="round"
          />
          <path
            d="M1.85 12.1 3.1 7.15A1.1 1.1 0 0 1 4.16 6.3h10.06a.95.95 0 0 1 .92 1.18l-1.1 4.62a1.15 1.15 0 0 1-1.12.9H2.8a1 1 0 0 1-.95-1.28Z"
            fill="currentColor"
            fill-opacity="0.22"
            stroke="currentColor"
            stroke-width="1.2"
            stroke-linejoin="round"
          />
        </>
      );

    case 'rust':
      return (
        <>
          <circle
            cx="8"
            cy="8"
            r="6.15"
            stroke="currentColor"
            stroke-width="1.3"
            stroke-dasharray="1.55 1.67"
          />
          <circle
            cx="8"
            cy="8"
            r="5.1"
            fill="currentColor"
            fill-opacity="0.14"
            stroke="currentColor"
            stroke-width="1.15"
          />
          <path
            d="M6.2 10.6V5.4h2.15a1.45 1.45 0 0 1 .1 2.9H6.2M8.25 8.3l1.65 2.3"
            stroke="currentColor"
            stroke-width="1.3"
            stroke-linecap="round"
            stroke-linejoin="round"
          />
        </>
      );

    case 'typescript':
      return (
        <>
          <rect x="1.5" y="1.5" width="13" height="13" rx="2.2" fill="currentColor" />
          <path
            d="M4.1 6.8h3.7M5.95 6.8v4.6"
            stroke="#ffffff"
            stroke-width="1.3"
            stroke-linecap="round"
          />
          <path
            d="M12.05 7.45c-.3-.55-.85-.75-1.45-.75-.85 0-1.45.45-1.45 1.1 0 .75.6 1.02 1.55 1.25.95.23 1.45.55 1.45 1.2 0 .7-.65 1.2-1.6 1.2-.75 0-1.35-.25-1.7-.82"
            stroke="#ffffff"
            stroke-width="1.25"
            stroke-linecap="round"
            stroke-linejoin="round"
          />
        </>
      );

    case 'javascript':
      return (
        <>
          <rect x="1.5" y="1.5" width="13" height="13" rx="2.2" fill="currentColor" />
          <path
            d="M6.9 6.6v3.55a1.35 1.35 0 0 1-1.35 1.35c-.55 0-.98-.22-1.25-.62"
            stroke="#1c1917"
            stroke-width="1.35"
            stroke-linecap="round"
          />
          <path
            d="M12.1 7.4c-.3-.52-.8-.75-1.4-.75-.8 0-1.38.42-1.38 1.08 0 .72.58 1 1.48 1.22.92.22 1.42.54 1.42 1.18 0 .72-.62 1.22-1.56 1.22-.72 0-1.3-.24-1.65-.8"
            stroke="#1c1917"
            stroke-width="1.3"
            stroke-linecap="round"
            stroke-linejoin="round"
          />
        </>
      );

    case 'react_ts':
    case 'react':
      return (
        <>
          <circle cx="8" cy="8" r="1.35" fill="currentColor" />
          <ellipse cx="8" cy="8" rx="6.2" ry="2.45" stroke="currentColor" stroke-width="1.15" />
          <ellipse
            cx="8"
            cy="8"
            rx="6.2"
            ry="2.45"
            stroke="currentColor"
            stroke-width="1.15"
            transform="rotate(60 8 8)"
          />
          <ellipse
            cx="8"
            cy="8"
            rx="6.2"
            ry="2.45"
            stroke="currentColor"
            stroke-width="1.15"
            transform="rotate(120 8 8)"
          />
        </>
      );

    case 'markdown':
      return (
        <>
          <path
            d="M2 11.5V4.5l2.7 3.2 2.7-3.2v7"
            stroke="currentColor"
            stroke-width="1.5"
            stroke-linecap="round"
            stroke-linejoin="round"
          />
          <path
            d="M12 4.5v6.8m-2.1-2.1 2.1 2.2 2.1-2.2"
            stroke="currentColor"
            stroke-width="1.5"
            stroke-linecap="round"
            stroke-linejoin="round"
          />
        </>
      );

    case 'json':
      return (
        <>
          <path
            d="M5.8 3C4.6 3 4.1 3.7 4.1 4.7v1.8c0 .8-.5 1.3-1.3 1.5.8.2 1.3.7 1.3 1.5v1.8c0 1 .5 1.7 1.7 1.7"
            stroke="currentColor"
            stroke-width="1.45"
            stroke-linecap="round"
            stroke-linejoin="round"
          />
          <path
            d="M10.2 3c1.2 0 1.7.7 1.7 1.7v1.8c0 .8.5 1.3 1.3 1.5-.8.2-1.3.7-1.3 1.5v1.8c0 1-.5 1.7-1.7 1.7"
            stroke="currentColor"
            stroke-width="1.45"
            stroke-linecap="round"
            stroke-linejoin="round"
          />
        </>
      );

    case 'toml':
      return (
        <>
          <path
            d="M4.2 2.5H2.4v11h1.8M11.8 2.5h1.8v11h-1.8"
            stroke="currentColor"
            stroke-opacity="0.72"
            stroke-width="1.4"
            stroke-linecap="round"
            stroke-linejoin="round"
          />
          <path
            d="M5.3 5.2h5.4M8 5.2v6.1"
            stroke="currentColor"
            stroke-width="1.55"
            stroke-linecap="round"
          />
        </>
      );

    case 'yaml':
      return (
        <>
          <circle cx="3.1" cy="4.2" r="1" fill="currentColor" />
          <path
            d="M5.6 4.2h7.6M5.6 8h5.2M5.6 11.8h7.2"
            stroke="currentColor"
            stroke-width="1.4"
            stroke-linecap="round"
          />
          <path
            d="M3.1 6.7v5.1h1.1"
            stroke="currentColor"
            stroke-opacity="0.65"
            stroke-width="1.2"
            stroke-linecap="round"
            stroke-linejoin="round"
          />
          <circle cx="12.9" cy="8" r="1" fill="currentColor" fill-opacity="0.7" />
        </>
      );

    case 'html':
      return (
        <path
          d="M5.1 4.4 1.8 8l3.3 3.6M10.9 4.4 14.2 8l-3.3 3.6M9.1 3.1l-2.2 9.8"
          stroke="currentColor"
          stroke-width="1.45"
          stroke-linecap="round"
          stroke-linejoin="round"
        />
      );

    case 'css':
    case 'scss':
      return (
        <path
          d="M6.4 2.7 4.7 13.3M11.3 2.7 9.6 13.3M3 6h10.5M2.4 10.2h10.5"
          stroke="currentColor"
          stroke-width="1.4"
          stroke-linecap="round"
        />
      );

    case 'java':
      return (
        <>
          <path
            d="M3.2 7.2h7.4v3.4a3.2 3.2 0 0 1-3.2 3.2h-1a3.2 3.2 0 0 1-3.2-3.2V7.2Z"
            fill="currentColor"
            fill-opacity="0.16"
            stroke="currentColor"
            stroke-width="1.25"
            stroke-linejoin="round"
          />
          <path
            d="M10.6 8h1.1a1.55 1.55 0 0 1 0 3.1h-1.1M2.8 14.3h8.4"
            stroke="currentColor"
            stroke-width="1.25"
            stroke-linecap="round"
          />
          <path
            d="M5.6 5.2c.25-.65-.25-1.1.1-1.75M8.2 5.2c.25-.65-.25-1.1.1-1.75"
            stroke="currentColor"
            stroke-width="1.15"
            stroke-linecap="round"
          />
        </>
      );

    case 'kotlin':
      return (
        <path
          d="M2.5 2.5h11L8 8l5.5 5.5h-11v-11Z"
          fill="currentColor"
          fill-opacity="0.82"
          stroke="currentColor"
          stroke-width="0.9"
          stroke-linejoin="round"
        />
      );

    case 'python':
      return (
        <>
          <path
            d="M7.95 2C5.9 2 5.1 2.9 5.1 4.4v1.5h3.5v.8H3.8c-1.1 0-1.8.8-1.8 2.4s.6 2.5 1.7 2.5H4.8v-1.7c0-1.1.8-1.9 2-1.9h3.4c.95 0 1.6-.65 1.6-1.6V4.2c0-1.3-1-2.2-3.85-2.2Z"
            style={{ fill: 'var(--file-icon-python-top)' }}
          />
          <path
            d="M8.05 14c2.05 0 2.85-.9 2.85-2.4v-1.5H7.4v-.8h4.8c1.1 0 1.8-.8 1.8-2.4s-.6-2.5-1.7-2.5h-1.1v1.7c0 1.1-.8 1.9-2 1.9H5.8c-.95 0-1.6.65-1.6 1.6v2.2c0 1.3 1 2.2 3.85 2.2Z"
            style={{ fill: 'var(--file-icon-python-bottom)' }}
          />
          <circle cx="6.55" cy="3.85" r="0.6" style={{ fill: 'var(--app-primary-background)' }} />
          <circle cx="9.45" cy="12.15" r="0.6" style={{ fill: 'var(--app-primary-background)' }} />
        </>
      );

    case 'go':
      return (
        <>
          <path
            d="M1.6 6.2h2.2M1.2 8h1.9M1.9 9.8h1.6"
            stroke="currentColor"
            stroke-width="1.15"
            stroke-linecap="round"
          />
          <path
            d="M8.45 6.4A2.2 2.2 0 1 0 8.5 9.6v-1.5H7"
            stroke="currentColor"
            stroke-width="1.35"
            stroke-linecap="round"
            stroke-linejoin="round"
          />
          <ellipse cx="12.4" cy="8" rx="1.85" ry="2.2" stroke="currentColor" stroke-width="1.35" />
        </>
      );

    case 'c':
      return (
        <path
          d="M11.6 5.25a4.4 4.4 0 1 0 0 5.5"
          stroke="currentColor"
          stroke-width="1.85"
          stroke-linecap="round"
        />
      );

    case 'cpp':
      return (
        <>
          <path
            d="M6.7 5.55a3.35 3.35 0 1 0 0 4.9"
            stroke="currentColor"
            stroke-width="1.6"
            stroke-linecap="round"
          />
          <path
            d="M8.9 6.6v2.8M7.5 8h2.8M12.9 6.6v2.8M11.5 8h2.8"
            stroke="currentColor"
            stroke-width="1.3"
            stroke-linecap="round"
          />
        </>
      );

    case 'csharp':
      return (
        <>
          <path
            d="M6.8 5.55a3.35 3.35 0 1 0 0 4.9"
            stroke="currentColor"
            stroke-width="1.6"
            stroke-linecap="round"
          />
          <path
            d="M10.4 5.2 9.4 10.8M13.1 5.2l-1 5.6M8.5 6.9h5.6M8.2 9.1h5.6"
            stroke="currentColor"
            stroke-width="1.15"
            stroke-linecap="round"
          />
        </>
      );

    case 'swift':
      return (
        <path
          d="M2.6 11.4c2.8 2 6.8 2.2 9.4.2 1.1.5 1.8.8 1.9 1.6.6-1.4.2-3.4-.9-4.9C11.9 5.5 10.1 3.7 8.4 2.5c1.1 1.7 1.4 3.4 1.1 4.7-1.6-1-3.3-2.5-4.7-4.1.7 1.6 1.7 3 2.9 4.2-1.5-.7-2.9-1.7-4.1-3 .8 1.9 2.3 3.5 4.2 4.6-1.8.3-3.6-.1-5.2-.9Z"
          fill="currentColor"
          fill-opacity="0.88"
        />
      );

    case 'ruby':
      return (
        <>
          <path
            d="M4.3 3.2h7.4l2.4 3.2L8 13.4 1.9 6.4l2.4-3.2Z"
            fill="currentColor"
            fill-opacity="0.18"
            stroke="currentColor"
            stroke-width="1.25"
            stroke-linejoin="round"
          />
          <path
            d="M1.9 6.4h12.2M5.7 6.4 8 13.4l2.3-7M5.7 6.4 4.3 3.2M10.3 6.4l1.4-3.2"
            stroke="currentColor"
            stroke-opacity="0.7"
            stroke-width="1"
            stroke-linejoin="round"
          />
        </>
      );

    case 'php':
      return (
        <>
          <ellipse
            cx="8"
            cy="8"
            rx="6.6"
            ry="3.9"
            fill="currentColor"
            fill-opacity="0.16"
            stroke="currentColor"
            stroke-width="1.2"
          />
          <path
            d="M6.4 9.7 7.1 6.3M7.1 7.6c.45-.45 1.1-.45 1.4 0 .25.32.22.95-.08 1.4M9.8 9.7l.7-3.4M4.1 8.4h1.35a.9.9 0 0 0 .15-1.78H4.5l-.6 3.08"
            stroke="currentColor"
            stroke-width="1.05"
            stroke-linecap="round"
            stroke-linejoin="round"
          />
          <path
            d="M11.15 8.4h1.2a.85.85 0 0 0 .15-1.68h-.98l-.56 2.98"
            stroke="currentColor"
            stroke-width="1.05"
            stroke-linecap="round"
            stroke-linejoin="round"
          />
        </>
      );

    case 'vue':
      return (
        <>
          <path
            d="M1.8 3.2 8 13.6l6.2-10.4h-2.5L8 9.4 4.3 3.2H1.8Z"
            fill="currentColor"
          />
          <path
            d="M4.3 3.2 8 9.4l3.7-6.2H9.4L8 5.6 6.6 3.2H4.3Z"
            fill="#35495e"
            fill-opacity="0.72"
          />
        </>
      );

    case 'svelte':
      return (
        <path
          d="M11.6 3.9a2.4 2.4 0 0 0-3.3-.6L5.1 5.4A2.35 2.35 0 0 0 5.3 9.2l2.1 1.1a.9.9 0 0 1 .1 1.5l-2.3 1.4a2.25 2.25 0 0 1-2.9-.7m2.1-.4a2.4 2.4 0 0 0 3.3.6l3.2-2.1a2.35 2.35 0 0 0-.2-3.8L8.6 5.7a.9.9 0 0 1-.1-1.5l2.3-1.4"
          stroke="currentColor"
          stroke-width="1.4"
          stroke-linecap="round"
          stroke-linejoin="round"
        />
      );

    case 'shell':
    case 'powershell':
      return (
        <>
          <rect
            x="1.6"
            y="2.6"
            width="12.8"
            height="10.8"
            rx="1.8"
            fill="currentColor"
            fill-opacity="0.14"
            stroke="currentColor"
            stroke-width="1.25"
          />
          <path
            d="m4.4 6.1 2.2 1.9-2.2 1.9M7.9 10.2h3.5"
            stroke="currentColor"
            stroke-width="1.35"
            stroke-linecap="round"
            stroke-linejoin="round"
          />
        </>
      );

    case 'sql':
      return (
        <>
          <ellipse
            cx="8"
            cy="4.2"
            rx="4.8"
            ry="1.8"
            fill="currentColor"
            fill-opacity="0.2"
            stroke="currentColor"
            stroke-width="1.2"
          />
          <path
            d="M3.2 4.2v7.6c0 1 2.15 1.8 4.8 1.8s4.8-.8 4.8-1.8V4.2"
            stroke="currentColor"
            stroke-width="1.2"
          />
          <path
            d="M3.2 8c0 1 2.15 1.8 4.8 1.8s4.8-.8 4.8-1.8"
            stroke="currentColor"
            stroke-width="1.15"
          />
        </>
      );

    case 'docker':
      return (
        <>
          <rect x="4.6" y="4.2" width="2" height="2" rx="0.3" fill="currentColor" />
          <rect x="7.1" y="4.2" width="2" height="2" rx="0.3" fill="currentColor" />
          <rect x="7.1" y="6.7" width="2" height="2" rx="0.3" fill="currentColor" />
          <rect x="4.6" y="6.7" width="2" height="2" rx="0.3" fill="currentColor" />
          <rect x="2.1" y="6.7" width="2" height="2" rx="0.3" fill="currentColor" />
          <rect x="9.6" y="6.7" width="2" height="2" rx="0.3" fill="currentColor" />
          <path
            d="M1.4 9.5h11.3c.7 0 1.4-.3 1.9-.9-.2 2.4-1.9 4.5-5.5 4.5-3.9 0-6.8-1.2-7.7-3.6Z"
            fill="currentColor"
            fill-opacity="0.88"
          />
        </>
      );

    case 'git':
      return (
        <>
          <circle cx="4.8" cy="3.6" r="1.5" stroke="currentColor" stroke-width="1.3" />
          <circle cx="4.8" cy="12.4" r="1.5" stroke="currentColor" stroke-width="1.3" />
          <circle cx="11.4" cy="5.6" r="1.5" stroke="currentColor" stroke-width="1.3" />
          <path
            d="M4.8 5.1v5.8M11.4 7.1c0 1.8-1.4 2.4-3.7 2.8-1.6.28-2.9.45-2.9 1"
            stroke="currentColor"
            stroke-width="1.3"
            stroke-linecap="round"
          />
        </>
      );

    case 'xml':
      return (
        <path
          d="M4.9 4.8 1.9 8l3 3.2M11.1 4.8l3 3.2-3 3.2M8.9 3.6 7.1 12.4"
          stroke="currentColor"
          stroke-width="1.35"
          stroke-linecap="round"
          stroke-linejoin="round"
        />
      );

    case 'svg':
      return (
        <>
          <path
            d="M3.2 12.4 8 3.2l4.8 9.2"
            stroke="currentColor"
            stroke-width="1.25"
            stroke-linecap="round"
            stroke-linejoin="round"
          />
          <circle cx="8" cy="3.2" r="1.25" fill="currentColor" />
          <circle cx="3.2" cy="12.4" r="1.25" fill="currentColor" />
          <circle cx="12.8" cy="12.4" r="1.25" fill="currentColor" />
          <path d="M4.5 9.2h7" stroke="currentColor" stroke-opacity="0.7" stroke-width="1.15" />
        </>
      );

    case 'image':
      return (
        <>
          <rect x="2" y="2.5" width="12" height="11" rx="1.7" stroke="currentColor" stroke-width="1.3" />
          <circle cx="5.6" cy="6" r="1.15" stroke="currentColor" stroke-width="1.15" />
          <path
            d="M2.8 12.2l3.4-3.4 2.3 2.3 1.9-1.9 2.4 2.4"
            stroke="currentColor"
            stroke-width="1.25"
            stroke-linecap="round"
            stroke-linejoin="round"
          />
        </>
      );

    case 'env':
      return (
        <>
          <path
            d="M8.9 2.1 4.4 8.5h3.5l-.8 5.4 4.5-6.4H8.1l.8-5.4Z"
            fill="currentColor"
            fill-opacity="0.2"
            stroke="currentColor"
            stroke-width="1.2"
            stroke-linejoin="round"
          />
          <circle cx="12.3" cy="3.5" r="0.9" fill="currentColor" />
        </>
      );

    case 'lock':
      return (
        <>
          <rect
            x="3"
            y="7"
            width="10"
            height="6.8"
            rx="1.5"
            fill="currentColor"
            fill-opacity="0.16"
            stroke="currentColor"
            stroke-width="1.25"
          />
          <path
            d="M5.4 7V5.1a2.6 2.6 0 0 1 5.2 0V7"
            stroke="currentColor"
            stroke-width="1.25"
            stroke-linecap="round"
          />
          <circle cx="8" cy="10.4" r="0.95" fill="currentColor" />
        </>
      );

    case 'config':
      return (
        <>
          <path
            d="M2.4 4.6h11.2M2.4 8h11.2M2.4 11.4h11.2"
            stroke="currentColor"
            stroke-opacity="0.7"
            stroke-width="1.25"
            stroke-linecap="round"
          />
          <circle cx="5.6" cy="4.6" r="1.4" fill="currentColor" />
          <circle cx="10.4" cy="8" r="1.4" fill="currentColor" />
          <circle cx="6.8" cy="11.4" r="1.4" fill="currentColor" />
        </>
      );

    case 'pdf':
      return (
        <>
          <path
            d="M4 2.1h5.3l3.3 3.3v8.4a1.1 1.1 0 0 1-1.1 1.1H4a1.1 1.1 0 0 1-1.1-1.1V3.2A1.1 1.1 0 0 1 4 2.1Z"
            fill="currentColor"
            fill-opacity="0.14"
            stroke="currentColor"
            stroke-width="1.2"
            stroke-linejoin="round"
          />
          <path
            d="M9.3 2.1v3.3h3.3"
            stroke="currentColor"
            stroke-width="1.2"
            stroke-linejoin="round"
          />
          <path
            d="M5.2 11.2c1.2-.2 2.4-2.1 2.9-3.9.45 1.7 1.4 3.2 2.7 3.2.5 0 .7-.45.2-.8-.6-.4-2.6-.1-5.8 1.5Z"
            stroke="currentColor"
            stroke-width="1.1"
            stroke-linecap="round"
            stroke-linejoin="round"
          />
        </>
      );

    case 'table':
      return (
        <>
          <rect
            x="2"
            y="2.6"
            width="12"
            height="10.8"
            rx="1.4"
            fill="currentColor"
            fill-opacity="0.12"
            stroke="currentColor"
            stroke-width="1.25"
          />
          <path
            d="M2 6.2h12M2 9.8h12M6.2 2.6v10.8"
            stroke="currentColor"
            stroke-width="1.15"
          />
        </>
      );

    case 'archive':
      return (
        <>
          <rect
            x="2.2"
            y="2.6"
            width="11.6"
            height="10.8"
            rx="1.5"
            fill="currentColor"
            fill-opacity="0.14"
            stroke="currentColor"
            stroke-width="1.25"
          />
          <path
            d="M7.3 2.6v1.6M8.7 4.2v1.6M7.3 5.8v1.6M8.7 7.4v1.6"
            stroke="currentColor"
            stroke-width="1.25"
            stroke-linecap="round"
          />
          <rect x="6.7" y="9.2" width="2.6" height="2.4" rx="0.6" stroke="currentColor" stroke-width="1.15" />
        </>
      );

    case 'audio':
      return (
        <path
          d="M2.5 6.5v3M5.25 4.2v7.6M8 2.6v10.8M10.75 4.8v6.4M13.5 6.5v3"
          stroke="currentColor"
          stroke-width="1.4"
          stroke-linecap="round"
        />
      );

    case 'video':
      return (
        <>
          <rect
            x="1.8"
            y="3.5"
            width="9"
            height="9"
            rx="1.7"
            stroke="currentColor"
            stroke-width="1.3"
          />
          <path
            d="M10.8 6.4l3.4-2v7.2l-3.4-2"
            stroke="currentColor"
            stroke-width="1.3"
            stroke-linecap="round"
            stroke-linejoin="round"
          />
        </>
      );

    case 'text':
      return (
        <>
          <path
            d="M4 2.2h5.2l3.3 3.3v8.3a1.2 1.2 0 0 1-1.2 1.2H4a1.2 1.2 0 0 1-1.2-1.2V3.4A1.2 1.2 0 0 1 4 2.2z"
            stroke="currentColor"
            stroke-width="1.25"
            stroke-linejoin="round"
          />
          <path
            d="M9.2 2.2v3.3h3.3"
            stroke="currentColor"
            stroke-width="1.25"
            stroke-linejoin="round"
          />
          <path
            d="M5.4 8.6h5.2M5.4 11.2h3.4"
            stroke="currentColor"
            stroke-width="1.2"
            stroke-linecap="round"
          />
        </>
      );

    case 'file':
    default:
      return (
        <>
          <path
            d="M4 2.2h5.2l3.3 3.3v8.3a1.2 1.2 0 0 1-1.2 1.2H4a1.2 1.2 0 0 1-1.2-1.2V3.4A1.2 1.2 0 0 1 4 2.2z"
            stroke="currentColor"
            stroke-width="1.25"
            stroke-linejoin="round"
          />
          <path
            d="M9.2 2.2v3.3h3.3"
            stroke="currentColor"
            stroke-width="1.25"
            stroke-linejoin="round"
          />
        </>
      );
  }
}

export function FileTypeIcon({
  name = '',
  isDir = false,
  expanded = false,
  kind,
  size = 15,
  class: className,
}: FileTypeIconProps) {
  const resolvedKind = kind ?? classifyFileIcon(name, isDir, expanded);
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 16 16"
      fill="none"
      class={`file-type-svg file-type-${resolvedKind}${className ? ` ${className}` : ''}`}
      aria-hidden="true"
    >
      {renderIconGlyph(resolvedKind)}
    </svg>
  );
}
