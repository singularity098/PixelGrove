import { get } from './api';
import { Pager, type FolderHit, type MediaItem, type MediaSource, type Paged } from './media.svelte';

/** Search results for one query: matching folders plus a growing list of media. */
export class SearchResults implements MediaSource {
  folders: FolderHit[] = $state([]);
  items: MediaItem[] = $state([]);
  total: number | null = $state(null);
  loading = $state(false);
  error = $state('');
  private readonly pager = new Pager();
  private done = false;

  constructor(private readonly query: string) {}

  remove(id: number): void {
    const index = this.items.findIndex((item) => item.id === id);
    if (index < 0) return;
    this.items.splice(index, 1);
    this.pager.drop(id);
    if (this.total !== null) this.total--;
  }

  async more(): Promise<boolean> {
    if (this.loading || this.error || this.done) return false;
    this.loading = true;
    try {
      const { fresh, total, done } = await this.pager.next(async (offset) => {
        const page = await get<{ folders: FolderHit[]; media: Paged<MediaItem> }>(
          `/search?q=${encodeURIComponent(this.query)}&offset=${offset}&limit=120`,
        );
        if (offset === 0) this.folders = page.folders;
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
}
