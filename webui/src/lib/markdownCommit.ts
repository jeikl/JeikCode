/** Recognize a whole inline-code hash only when nearby prose explicitly refers to a commit. */
export function isCommitHash(text: string, before: string, after: string): boolean {
  if (!/^[0-9a-f]{7,40}$/i.test(text)) return false;
  const cue = '(?:commits?|commit(?:ted)?|revisions?|git\\s+(?:show|revert|cherry-pick)|提交(?:记录|号|哈希|ID)?|版本提交)';
  return new RegExp(`${cue}\\s*[:：#(（]?\\s*$`, 'i').test(before.slice(-80)) ||
    new RegExp(`^\\s*[)）]?\\s*(?:的)?\\s*${cue}`, 'i').test(after.slice(0, 80));
}
