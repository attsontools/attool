import type { InstalledPlugin } from './types';

export function developmentIdentity(key: string) {
  const match = /^dev_([0-9a-f]{64})_([a-z0-9.-]+)$/.exec(key);
  return match ? { digest: match[1]!, appId: match[2]! } : null;
}

export function manifestId(key: string) {
  return developmentIdentity(key)?.appId ?? key;
}

export function sameInstallation(a: InstalledPlugin, b: InstalledPlugin) {
  const dev = developmentIdentity(a.appId);
  return dev ? dev.appId === developmentIdentity(b.appId)?.appId : a.appId === b.appId;
}
