export function isAssetMatch(m: { url: string; id: string; rawId: string; type: string }, url: string, file: string): boolean {
  if ((m.url === url || m.rawId === file) && m.type === 'asset') {
    return true;
  }
  return false;
}
