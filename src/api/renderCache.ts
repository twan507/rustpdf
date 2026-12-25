import { pdfApi } from "./pdfApi";

export type RenderPriority = 0 | 1 | 2; // 0 = active viewport/tile, 1 = neighbor prefetch, 2 = thumbnails

/**
 * Single source of truth for page render scale shared by PageSlot and directional prefetch,
 * guaranteeing 100% cache-key alignment across views and prefetches.
 */
export function computePageRenderScale(zoom: number, dpr: number): number {
  const baseDensity = zoom <= 1.5 ? Math.max(2.2, dpr * 1.75) : Math.max(1.4, dpr);
  return Math.min(3.8, zoom * (96 / 72) * baseDensity);
}

interface QueuedJob<T> {
  priority: RenderPriority;
  run: () => Promise<T>;
  isCancelled?: () => boolean;
  resolve: (val: T) => void;
  reject: (err: unknown) => void;
}

const queues: [QueuedJob<unknown>[], QueuedJob<unknown>[], QueuedJob<unknown>[]] = [[], [], []];
let activeHigh = 0; // Priority 0 + 1
let activeLow = 0; // Priority 2 (thumbnails)
const MAX_HIGH_CONCURRENCY = 3;
const MAX_LOW_CONCURRENCY = 2;

function pumpScheduler(): void {
  // Always drain Priority 0 (active viewport) then Priority 1 (prefetch) first
  while (activeHigh < MAX_HIGH_CONCURRENCY) {
    const job = queues[0].shift() ?? queues[1].shift();
    if (!job) break;
    if (job.isCancelled?.()) {
      job.reject(new Error("cancelled"));
      continue;
    }
    activeHigh += 1;
    job
      .run()
      .then(job.resolve, job.reject)
      .finally(() => {
        activeHigh = Math.max(0, activeHigh - 1);
        pumpScheduler();
      });
  }

  // Run Priority 2 (thumbnails) only when no Priority 0 active viewport renders are waiting
  while (activeLow < MAX_LOW_CONCURRENCY && queues[0].length === 0) {
    const job = queues[2].shift();
    if (!job) break;
    if (job.isCancelled?.()) {
      job.reject(new Error("cancelled"));
      continue;
    }
    activeLow += 1;
    job
      .run()
      .then(job.resolve, job.reject)
      .finally(() => {
        activeLow = Math.max(0, activeLow - 1);
        pumpScheduler();
      });
  }
}

function scheduleRender<T>(
  priority: RenderPriority,
  run: () => Promise<T>,
  isCancelled?: () => boolean
): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    queues[priority].push({
      priority,
      run: run as () => Promise<unknown>,
      isCancelled,
      resolve: resolve as (v: unknown) => void,
      reject,
    });
    pumpScheduler();
  });
}

// Cross-tab persistent LRU caches (never wiped on tab switch; evicted on tab close)
const MAX_PAGE_ENTRIES = 12;
const MAX_TILE_ENTRIES = 6;
const MAX_THUMB_ENTRIES = 160;

const pageCache = new Map<string, string>();
const pageInflight = new Map<string, Promise<string>>();

const tileCache = new Map<string, string>();
const tileInflight = new Map<string, Promise<string>>();

const thumbCache = new Map<string, string>();
const thumbInflight = new Map<string, Promise<string>>();

type ThumbEvictListener = (key: string, url: string) => void;
const thumbEvictListeners = new Set<ThumbEvictListener>();

export function onThumbCacheEvict(listener: ThumbEvictListener): () => void {
  thumbEvictListeners.add(listener);
  return () => {
    thumbEvictListeners.delete(listener);
  };
}

function notifyThumbEvict(key: string, url: string): void {
  for (const fn of thumbEvictListeners) {
    try {
      fn(key, url);
    } catch {
      // ignore listener errors
    }
  }
}

export function makeThumbCacheKey(
  docId: string,
  pageRev: number,
  pageIdx: number,
  maxWidth: number
): string {
  return `${docId}:${pageRev}:${pageIdx}:${maxWidth}`;
}

function lruGet(cache: Map<string, string>, key: string): string | undefined {
  const val = cache.get(key);
  if (val !== undefined) {
    cache.delete(key);
    cache.set(key, val);
  }
  return val;
}

function lruSet(
  cache: Map<string, string>,
  key: string,
  url: string,
  maxEntries: number,
  revokeDelayMs: number,
  onEvict?: (k: string, u: string) => void
): void {
  const existing = cache.get(key);
  if (existing && existing !== url) {
    window.setTimeout(() => URL.revokeObjectURL(existing), revokeDelayMs);
  }
  cache.delete(key);
  cache.set(key, url);
  while (cache.size > maxEntries) {
    const oldestKey = cache.keys().next().value;
    if (!oldestKey) break;
    const oldestUrl = cache.get(oldestKey);
    cache.delete(oldestKey);
    if (oldestUrl) {
      onEvict?.(oldestKey, oldestUrl);
      window.setTimeout(() => URL.revokeObjectURL(oldestUrl), revokeDelayMs);
    }
  }
}

export function makePageCacheKey(docId: string, pageRev: number, pageIdx: number, renderScale: number): string {
  return `${docId}:${pageRev}:${pageIdx}:${Math.round(renderScale * 100)}`;
}

export function getCachedPageUrl(
  docId: string,
  pageRev: number,
  pageIdx: number,
  renderScale: number
): string | null {
  return lruGet(pageCache, makePageCacheKey(docId, pageRev, pageIdx, renderScale)) ?? null;
}

export function fetchCachedPageUrl(
  docId: string,
  pageRev: number,
  pageIdx: number,
  renderScale: number,
  priority: RenderPriority = 0,
  isCancelled?: () => boolean
): Promise<string> {
  const key = makePageCacheKey(docId, pageRev, pageIdx, renderScale);
  const hit = lruGet(pageCache, key);
  if (hit) return Promise.resolve(hit);
  const existing = pageInflight.get(key);
  if (existing) return existing;

  const p = scheduleRender(
    priority,
    () => pdfApi.renderPageUrl(docId, pageIdx, renderScale),
    isCancelled
  )
    .then((url) => {
      pageInflight.delete(key);
      lruSet(pageCache, key, url, MAX_PAGE_ENTRIES, 1500);
      return url;
    })
    .catch((err) => {
      pageInflight.delete(key);
      throw err;
    });
  pageInflight.set(key, p);
  return p;
}

export function fetchCachedTileUrl(
  docId: string,
  pageRev: number,
  pageIdx: number,
  virtualW: number,
  virtualH: number,
  tileX: number,
  tileY: number,
  tileW: number,
  tileH: number,
  isCancelled?: () => boolean
): Promise<string> {
  const key = `${docId}:${pageRev}:${pageIdx}:${virtualW}x${virtualH}:${tileX},${tileY},${tileW},${tileH}`;
  const hit = lruGet(tileCache, key);
  if (hit) return Promise.resolve(hit);
  const existing = tileInflight.get(key);
  if (existing) return existing;

  const p = scheduleRender(
    0,
    () => pdfApi.renderPageTileUrl(docId, pageIdx, virtualW, virtualH, tileX, tileY, tileW, tileH),
    isCancelled
  )
    .then((url) => {
      tileInflight.delete(key);
      lruSet(tileCache, key, url, MAX_TILE_ENTRIES, 1500);
      return url;
    })
    .catch((err) => {
      tileInflight.delete(key);
      throw err;
    });
  tileInflight.set(key, p);
  return p;
}

export function getCachedThumbUrl(
  docId: string,
  pageRev: number,
  pageIdx: number,
  maxWidth: number
): string | null {
  const key = makeThumbCacheKey(docId, pageRev, pageIdx, maxWidth);
  return lruGet(thumbCache, key) ?? null;
}

export function fetchCachedThumbUrl(
  docId: string,
  pageRev: number,
  pageIdx: number,
  maxWidth: number,
  isCancelled?: () => boolean
): Promise<string> {
  const key = makeThumbCacheKey(docId, pageRev, pageIdx, maxWidth);
  const hit = lruGet(thumbCache, key);
  if (hit) return Promise.resolve(hit);
  const existing = thumbInflight.get(key);
  if (existing) return existing;

  const p = scheduleRender(
    2,
    () => pdfApi.renderThumbnailUrl(docId, pageIdx, maxWidth),
    isCancelled
  )
    .then((url) => {
      thumbInflight.delete(key);
      lruSet(thumbCache, key, url, MAX_THUMB_ENTRIES, 2000, notifyThumbEvict);
      return url;
    })
    .catch((err) => {
      thumbInflight.delete(key);
      throw err;
    });
  thumbInflight.set(key, p);
  return p;
}

function evictPrefix(
  cache: Map<string, string>,
  prefix: string,
  onEvict?: (k: string, u: string) => void
): void {
  for (const [k, url] of Array.from(cache.entries())) {
    if (k.startsWith(prefix)) {
      cache.delete(k);
      onEvict?.(k, url);
      window.setTimeout(() => URL.revokeObjectURL(url), 1500);
    }
  }
}

export function evictDocRenderCache(docId: string): void {
  const prefix = `${docId}:`;
  evictPrefix(pageCache, prefix);
  evictPrefix(tileCache, prefix);
  evictPrefix(thumbCache, prefix, notifyThumbEvict);
}
