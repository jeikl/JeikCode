export type ReasoningHistory = 'include' | 'exclude';

/** Reasoning models default to sending reasoning history unless the user or
 * existing configuration explicitly chose otherwise. */
export function defaultReasoningHistory(
  reasoningModel: boolean,
  configured?: string | null,
): ReasoningHistory {
  if (configured === 'include' || configured === 'exclude') return configured;
  return reasoningModel ? 'include' : 'exclude';
}
