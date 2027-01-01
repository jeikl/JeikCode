/**
 * 模型能力图标集合（统一 16×16 线性视觉语言）：
 * - text: 复用左上角侧栏会话图标，代表文本/对话能力
 * - image: 图片理解能力
 * - video / audio / richMedia: 预置的多模态能力图标，待后端能力字段透出后直接复用
 * - reasoning / reasoningHistory: 思考模型与思考历史回传能力
 */

export interface CapabilityIconProps {
  size?: number;
}

export function TextCapabilityIcon({ size = 13 }: CapabilityIconProps) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M2.5 4.5A2 2 0 0 1 4.5 2.5h7a2 2 0 0 1 2 2v5a2 2 0 0 1-2 2h-4.5L4 14v-2.5h-.5a2 2 0 0 1-2-2v-5z" />
    </svg>
  );
}

export function ImageCapabilityIcon({ size = 13 }: CapabilityIconProps) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <rect x="2" y="2.5" width="12" height="11" rx="1.7" />
      <circle cx="5.6" cy="6" r="1.15" />
      <path d="M2.8 12.2l3.4-3.4 2.3 2.3 1.9-1.9 2.4 2.4" />
    </svg>
  );
}

export function VideoCapabilityIcon({ size = 13 }: CapabilityIconProps) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <rect x="1.8" y="3.5" width="9" height="9" rx="1.7" />
      <path d="M10.8 6.4l3.4-2v7.2l-3.4-2" />
    </svg>
  );
}

export function AudioCapabilityIcon({ size = 13 }: CapabilityIconProps) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" aria-hidden="true">
      <path d="M2.5 6.5v3M5.25 4.2v7.6M8 2.6v10.8M10.75 4.8v6.4M13.5 6.5v3" />
    </svg>
  );
}

export function RichMediaCapabilityIcon({ size = 13 }: CapabilityIconProps) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M4 2.2h5.2l3.3 3.3v8.3a1.2 1.2 0 0 1-1.2 1.2H4a1.2 1.2 0 0 1-1.2-1.2V3.4A1.2 1.2 0 0 1 4 2.2z" />
      <path d="M9.2 2.2v3.3h3.3" />
      <path d="M5.4 8.6h5.2M5.4 11.2h3.4" />
    </svg>
  );
}

export function ReasoningCapabilityIcon({ size = 13 }: CapabilityIconProps) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M6.2 2.5a3.5 3.5 0 0 0-3.4 4.4A2.8 2.8 0 0 0 4 12.3a3.2 3.2 0 0 0 4.2 1.1V2.5z" />
      <path d="M9.8 2.5a3.5 3.5 0 0 1 3.4 4.4 2.8 2.8 0 0 1-1.2 5.4 3.2 3.2 0 0 1-4.2 1.1V2.5z" />
    </svg>
  );
}

export function ReasoningHistoryCapabilityIcon({ size = 13 }: CapabilityIconProps) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M2.5 8a5.5 5.5 0 1 0 1.6-3.9" />
      <path d="M2.5 2.8v3.6H6" />
      <path d="M8 5.4V8l1.8 1.1" />
    </svg>
  );
}

export const MODEL_CAPABILITY_ICONS = {
  text: TextCapabilityIcon,
  image: ImageCapabilityIcon,
  video: VideoCapabilityIcon,
  audio: AudioCapabilityIcon,
  richMedia: RichMediaCapabilityIcon,
  reasoning: ReasoningCapabilityIcon,
  reasoningHistory: ReasoningHistoryCapabilityIcon,
} as const;
