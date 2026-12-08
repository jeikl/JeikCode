/** A remote snapshot may replace the editor only while no local edit or save is in flight. */
export function canSyncNetworkSecurity(dirty: boolean, saving: boolean): boolean {
  return !dirty && !saving;
}
