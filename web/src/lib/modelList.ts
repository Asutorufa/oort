import { providers } from "../api";

const cache = new Map<string, Promise<string[]>>();

/** The provider's model ids; failures are not cached so a later visit can retry. */
export function modelList(providerId: string): Promise<string[]> {
  let p = cache.get(providerId);
  if (!p) {
    p = providers.models(providerId).then((r) => r.models);
    p.catch(() => cache.delete(providerId));
    cache.set(providerId, p);
  }
  return p;
}

/** Forgets every list, e.g. after settings may have changed a provider. */
export const clearModelLists = () => cache.clear();
