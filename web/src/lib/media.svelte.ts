import { get } from './api';

export interface Cover {
  id: number;
  kind: 'image' | 'video';
  v: number;
}

export interface Album {
  id: number;
  name: string;
  path: string;
  count: number;
  latest_taken_at: number | null;
  cover: Cover | null;
  /** Shown only because "show hidden" is on. */
  hidden?: boolean;
}

export interface Subfolder {
  id: number;
  name: string;
  count: number;
  latest_taken_at: number | null;
  cover: Cover | null;
  hidden?: boolean;
}

export interface FolderDetail {
  id: number;
  name: string;
  path: string;
  media_count: number;
  breadcrumbs: { id: number; name: string }[];
  subfolders: Subfolder[];
  /** Shown only because "show hidden" is on: this folder is hidden, or one above it. */
  hidden?: 'this' | 'parent';
  /** False on read-only mounts: nothing in it can be moved, trashed or deleted. */
  writable: boolean;
}

export interface MediaItem {
  id: number;
  name: string;
  kind: 'image' | 'video';
  width: number | null;
  height: number | null;
  taken_at: number;
  duration_ms: number | null;
  size: number;
  v: number;
  /** Shown only because "show hidden" is on. */
  hidden?: boolean;
}

/** Anything the viewer can page through. */
export interface MediaSource {
  readonly items: MediaItem[];
  readonly total: number | null;
  more(): Promise<boolean>;
  /** Drops an item that no longer belongs (e.g. moved to the trash). */
  remove(id: number): void;
}

export interface FolderHit {
  id: number;
  name: string;
  path: string;
  count: number;
  cover: Cover | null;
}

export interface TreeFolder {
  id: number;
  name: string;
  path: string;
  media_count: number;
  total_count: number;
  subfolder_count: number;
  latest_taken_at: number | null;
  hidden?: boolean;
  /** False on read-only mounts: nothing can be copied or moved into it. */
  writable: boolean;
}

export interface MediaDetail extends Omit<MediaItem, 'hidden'> {
  folder_id?: number;
  /** Absent for share links. */
  path?: string;
  modified_at: number;
  tz_offset: number | null;
  camera_make: string | null;
  camera_model: string | null;
  lens: string | null;
  latitude?: number | null;
  longitude?: number | null;
  description: string | null;
  favorite?: boolean;
  /** Shown only because "show hidden" is on: hidden itself, or in a hidden folder. */
  hidden?: 'photo' | 'folder';
  /** Its folder can be changed (move, trash, delete). Absent for share links. */
  writable?: boolean;
}

export interface Paged<T> {
  items: T[];
  total: number;
}

type Versioned = { id: number; v: number };

/** Where a page fetches media from: the library, or a share link. */
export interface MediaUrls {
  thumb(m: Versioned): string;
  large(m: Versioned): string;
  /** The original; null when not allowed (a share with downloads off, for photos). */
  file(m: Versioned & { kind: string }): string | null;
  /** Every pixel, converted for browsers that can't show the original (JPEG XL); null
   *  like `file`. */
  full(m: Versioned & { kind: string }): string | null;
  download(m: Versioned): string | null;
  detail(id: number): string;
}

export const libraryUrls: MediaUrls = {
  thumb: (m) => `/api/media/${m.id}/preview/thumb?v=${m.v}`,
  large: (m) => `/api/media/${m.id}/preview/large?v=${m.v}`,
  file: (m) => `/api/media/${m.id}/file?v=${m.v}`,
  full: (m) => `/api/media/${m.id}/preview/full?v=${m.v}`,
  download: (m) => `/api/media/${m.id}/file?v=${m.v}&download=true`,
  detail: (id) => `/media/${id}`,
};

export function shareUrls(token: string, allowDownload: boolean): MediaUrls {
  const base = `/api/s/${token}/media`;
  return {
    thumb: (m) => `${base}/${m.id}/preview/thumb?v=${m.v}`,
    large: (m) => `${base}/${m.id}/preview/large?v=${m.v}`,
    file: (m) => (allowDownload || m.kind === 'video' ? `${base}/${m.id}/file?v=${m.v}` : null),
    full: (m) => (allowDownload ? `${base}/${m.id}/preview/full?v=${m.v}` : null),
    download: (m) => (allowDownload ? `${base}/${m.id}/file?v=${m.v}&download=true` : null),
    detail: (id) => `/s/${token}/media/${id}`,
  };
}

export const thumbUrl = libraryUrls.thumb;
export const largeUrl = libraryUrls.large;
export const fileUrl = (m: Versioned) => libraryUrls.file({ ...m, kind: 'video' })!;
export const downloadUrl = (m: Versioned) => libraryUrls.download(m)!;

/**
 * Fetches a list page by page. New photos turn up at the front and push the rest along, so
 * the next page can start with items that are already here (which would break the list: its
 * tiles are keyed by id); those are left out.
 */
export class Pager {
  /** Where the next page starts, on the server. */
  private offset = 0;
  private readonly seen = new Set<number>();

  /** The next items that aren't in the list yet, and whether they're the last. */
  async next<T>(load: (offset: number) => Promise<Paged<T>>): Promise<{ fresh: T[]; total: number; done: boolean }> {
    for (;;) {
      const { items, total } = await load(this.offset);
      this.offset += items.length;
      const fresh = items.filter((item) => {
        const { id } = item as { id: number };
        return !this.seen.has(id) && this.seen.add(id);
      });
      const done = !items.length || this.offset >= total;
      if (fresh.length || done) return { fresh, total, done };
    }
  }

  /** An item was removed, from the list and on the server. */
  drop(id: number): void {
    if (this.seen.delete(id)) this.offset--;
  }
}

/** A growing list loaded page by page. */
export class PagedList<T> {
  items: T[] = $state([]);
  total: number | null = $state(null);
  loading = $state(false);
  error = $state('');
  done = $state(false);
  /** Replaced when the list starts over, so a page still on its way is ignored. */
  private pager = new Pager();

  constructor(
    private readonly path: string,
    private readonly pageSize = 120,
  ) {}

  remove(id: number): void {
    const index = this.items.findIndex((item) => (item as { id: number }).id === id);
    if (index < 0) return;
    this.items.splice(index, 1);
    this.pager.drop(id);
    if (this.total !== null) this.total--;
  }

  /** Starts over from the first page (after a rescan, say). */
  reset(): Promise<boolean> {
    this.pager = new Pager();
    this.items = [];
    this.total = null;
    this.error = '';
    this.done = false;
    this.loading = false;
    return this.more();
  }

  /** Loads the next page; resolves to whether anything was added. */
  async more(): Promise<boolean> {
    if (this.loading || this.done || this.error) return false;
    this.loading = true;
    const { pager } = this;
    try {
      const sep = this.path.includes('?') ? '&' : '?';
      const { fresh, total, done } = await pager.next((offset) =>
        get<Paged<T>>(`${this.path}${sep}offset=${offset}&limit=${this.pageSize}`),
      );
      if (pager !== this.pager) return false;
      this.items.push(...fresh);
      this.done = done;
      this.total = done ? this.items.length : total;
      return fresh.length > 0;
    } catch (e) {
      if (pager === this.pager) this.error = (e as Error).message;
      return false;
    } finally {
      if (pager === this.pager) this.loading = false;
    }
  }
}

export function formatDate(seconds: number | null, withTime = false): string {
  if (seconds === null) return '';
  // Capture times are wall-clock values stored as if UTC.
  const date = new Date(seconds * 1000);
  return date.toLocaleDateString(undefined, {
    timeZone: 'UTC',
    year: 'numeric',
    month: 'short',
    day: 'numeric',
    ...(withTime ? { hour: 'numeric', minute: '2-digit' } : {}),
  });
}

export function formatDuration(ms: number | null): string {
  if (!ms) return '';
  const total = Math.round(ms / 1000);
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = String(total % 60).padStart(2, '0');
  return h ? `${h}:${String(m).padStart(2, '0')}:${s}` : `${m}:${s}`;
}

export function formatBytes(bytes: number): string {
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit++;
  }
  return `${value.toFixed(unit === 0 || value >= 10 ? 0 : 1)} ${units[unit]}`;
}

/** Whether the viewer shows `name` from the original file rather than the large preview:
 *  GIFs, whose preview is a still of the first frame. */
export function viewsOriginal(name: string): boolean {
  return /\.gif$/i.test(name);
}
