/**
 * Pure navigation-state helpers for synchronizing `projectHash` across draft
 * sessions and discarding stale startup bootstrap/restore responses once the
 * user has initiated a newer navigation action.
 */

export function resolveNewSessionProjectHash(
  currentHash: string,
  targetDir?: string,
  targetProjectHash?: string,
): string {
  return targetDir ? (targetProjectHash ?? '') : currentHash;
}

export function shouldApplyBootstrapProject(
  cancelled: boolean,
  project: unknown,
  currentNavSeq: number,
): boolean {
  return !cancelled && Boolean(project) && currentNavSeq === 0;
}

export function shouldApplyRestoredSession(
  cancelled: boolean,
  initialNavSeq: number,
  currentNavSeq: number,
): boolean {
  return !cancelled && currentNavSeq === initialNavSeq;
}
