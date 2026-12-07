// The app returns the visitor in a new tab, so the page's scroll position is carried across in
// localStorage: the return should look like the page they left, not a page load.
const STORAGE_KEY = 'pirsona_return_position';

interface Position {
  sessionId: string;
  path: string;
  scrollY: number;
}

let trackedSessionId: string | null = null;

function savePosition(): void {
  if (!document.hidden || !trackedSessionId) return;
  const position: Position = { sessionId: trackedSessionId, path: location.pathname, scrollY: window.scrollY };
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(position));
  } catch {
    // localStorage might not be available
  }
}

// The page goes hidden the moment the widget opens the app. Only the newest session is tracked, and
// one listener serves them all: pages remount the widget without destroying the old one.
export function trackPosition(sessionId: string): void {
  if (!trackedSessionId) document.addEventListener('visibilitychange', savePosition);
  trackedSessionId = sessionId;
}

// False when there is nothing to restore here: a different browser, or a returnUrl on another page.
export function restorePosition(sessionId: string): boolean {
  try {
    const saved: Position | null = JSON.parse(localStorage.getItem(STORAGE_KEY) || 'null');
    if (saved?.sessionId !== sessionId || saved.path !== location.pathname) return false;
    window.scrollTo({ top: saved.scrollY, behavior: 'instant' });
    return true;
  } catch {
    return false;
  }
}
