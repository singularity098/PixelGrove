import { api, get } from './api';

/** Which build the server is, and (for admins) the update check. */
export type Updates = {
  check: boolean;
  dev: boolean;
  notice: { version: string; build: number; url: string } | null;
};
type About = { line: string; updates: Updates | null };

export const about = $state<About>({ line: '', updates: null });

export function loadAbout(): void {
  get<About>('/about').then(
    (a) => Object.assign(about, a),
    () => {},
  );
}

export async function changeUpdates(change: { check?: boolean; dev?: boolean; dismiss?: boolean }): Promise<void> {
  about.updates = await api<Updates>('PUT', '/settings/updates', change);
}
