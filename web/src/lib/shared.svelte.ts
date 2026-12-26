import { get } from './api';
import { Pager, type MediaItem, type MediaSource, type Paged, type Subfolder } from './media.svelte';

export interface ShareInfo {
  /** 'items': several picked photos and videos, listed like a folder. */
  kind: 'media' | 'folder' | 'items';
  locked: boolean;
  name: string | null;
  allow_download: boolean;
  expires_at: number | null;
  media: MediaItem | null;
}

/** One folder inside a shared folder link (or a picked-items link), loaded page by page. */
export class SharedFolder implements MediaSource {
  name = $state('');
  subfolders: Subfolder[] = $state([]);
  items: MediaItem[] = $state([]);
  total: number | null = $state(null);
  loading = $state(false);
  error = $state('');
  private readonly pager = new Pager();
  private done = false;

  constructor(
    private readonly token: string,
    readonly path: string,
    /** Include everything below the folder (for slideshows). */
    private readonly recursive = false,
  ) {}

  async more(): Promise<boolean> {
    if (this.loading || this.error || this.done) return false;
    this.loading = true;
    try {
      const { fresh, total, done } = await this.pager.next(async (offset) => {
        const page = await get<{ name: string; subfolders: Subfolder[]; media: Paged<MediaItem> }>(
          `/s/${this.token}/folder?path=${encodeURIComponent(this.path)}&offset=${offset}&limit=200${this.recursive ? '&recursive=true' : ''}`,
        );
        if (offset === 0) {
          this.name = page.name;
          this.subfolders = page.subfolders;
        }
        return page.media;
      });
      this.items.push(...fresh);
      this.done = done;
      this.total = done ? this.items.length : total;
      return fresh.length > 0;
    } catch (e) {
      this.error = (e as Error).message;
      return false;
    } finally {
      this.loading = false;
    }
  }

  remove(): void {}
}
