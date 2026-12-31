/**
 * Opening videos in a player outside the browser. A page can't start a program, so it
 * either downloads a playlist (which the computer opens in its player) or follows a
 * link that a player has registered. Remembered per device, like the theme.
 */

import { post } from './api';

export const PLAYERS = [
  { id: 'playlist', name: 'Playlist file (.m3u)', link: '' },
  { id: 'potplayer', name: 'PotPlayer (Windows)', link: 'potplayer:{url}' },
  { id: 'iina', name: 'IINA (Mac)', link: 'iina://weblink?url={encodedUrl}' },
  { id: 'vlc-ios', name: 'VLC (iPhone, iPad)', link: 'vlc-x-callback://x-callback-url/stream?url={encodedUrl}' },
  { id: 'infuse', name: 'Infuse (iPhone, iPad, Mac, Apple TV)', link: 'infuse://x-callback-url/play?url={encodedUrl}' },
  { id: 'custom', name: 'Custom link', link: '' },
] as const;

export type PlayerId = (typeof PLAYERS)[number]['id'];

const PLAYER_KEY = 'pixelgrove-video-player';
const TEMPLATE_KEY = 'pixelgrove-video-player-link';

function read(key: string): string {
  try {
    return localStorage.getItem(key) ?? '';
  } catch {
    return '';
  }
}

function write(key: string, value: string): void {
  try {
    localStorage.setItem(key, value);
  } catch {
    // Not remembered; it still applies for this visit.
  }
}

class Player {
  id = $state<PlayerId>(PLAYERS.find((p) => p.id === read(PLAYER_KEY))?.id ?? 'playlist');
  /** The custom link, with {url} or {encodedUrl} where the video's address goes. */
  template = $state(read(TEMPLATE_KEY));

  choose(id: PlayerId): void {
    this.id = id;
    write(PLAYER_KEY, id);
  }

  setTemplate(template: string): void {
    this.template = template.trim();
    write(TEMPLATE_KEY, this.template);
  }

  /** Hands a video to the chosen player; returns what to tell the user. */
  async open(id: number, name: string): Promise<string> {
    const chosen = PLAYERS.find((p) => p.id === this.id)!;
    const template = this.id === 'custom' ? this.template : chosen.link;
    if (this.id === 'custom' && !/\{(url|encodedUrl)\}/.test(template)) {
      throw new Error('Set the custom player link under Account first.');
    }
    const { path } = await post<{ path: string }>(`/media/${id}/play-link`);
    const url = new URL(path, location.origin).href;
    if (this.id === 'playlist') {
      const playlist = `#EXTM3U\n#EXTINF:-1,${name.replace(/[\r\n]+/g, ' ')}\n${url}\n`;
      const link = document.createElement('a');
      link.href = URL.createObjectURL(new Blob([playlist], { type: 'audio/x-mpegurl' }));
      link.download = `${name}.m3u`;
      link.click();
      setTimeout(() => URL.revokeObjectURL(link.href), 60_000);
      return 'Playlist downloaded: open it to play';
    }
    location.href = template.replaceAll('{url}', url).replaceAll('{encodedUrl}', encodeURIComponent(url));
    return 'Opening in your player…';
  }
}

export const player = new Player();
