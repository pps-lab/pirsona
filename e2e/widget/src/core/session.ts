import { getConfig } from './config';
import { restorePosition } from './position';

// Set by the server on the URL the Pirsona app opens after verifying (returnUrlWithSession in server.js).
const RETURN_PARAM = 'pirsona_session';

export async function createWidgetSession(): Promise<{ sessionId: string }> {
  const { apiUrl, siteKey, returnUrl, appClipRedirect } = getConfig();
  const res = await fetch(`${apiUrl}widget/session`, {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      'x-api-key': siteKey,
    },
    // Where the app returns the visitor once verified (dropped server-side unless same-origin).
    body: JSON.stringify({ returnUrl: new URL(returnUrl || location.href, location.href).href, appClipRedirect: appClipRedirect !== false }),
  });

  if (!res.ok) {
    const data = await res.json().catch(() => ({}));
    if (data.code) console.error('[pirsona] ' + data.error);   // a key/origin misconfiguration: the integrator's to fix
    throw Object.assign(new Error(data.error || 'Failed to create widget session'), { code: data.code });
  }

  return res.json();
}

// Static widget hosts. Page loads can't use Oblivious HTTP, so the widget doesn't load from the API.
// They're subdomains of the RP ID, so passkeys keep working. A fixed map rather than anything read
// from the URL, so a link can't point a site at some other widget.
const WIDGET_HOSTS: Record<string, string> = {};

const widgetHost = (apiUrl: string): string | undefined => WIDGET_HOSTS[new URL(apiUrl).hostname];
const relayParam = () => new URLSearchParams(location.search).get('pirsona_ohttp');

// On by default wherever a static widget exists: the page makes no call to Pirsona's servers, and the
// widget does everything through the relay. Elsewhere, such as localhost, the widget calls the API
// directly. For debugging, ?pirsona_ohttp=0 turns it off, and =1 uses the relay with the API's widget.
export function relayMode(apiUrl: string): boolean {
  const param = relayParam();
  if (param === '0') return false;
  return param === '1' || Boolean(widgetHost(apiUrl));
}

export function relayWidgetUrl(apiUrl: string): string {
  const host = widgetHost(apiUrl);
  return host && relayParam() !== '1' ? `https://${host}/` : apiUrl;
}

// Reads the id off the address bar for good: it unlocks the proof, so it stays out of history and
// shared links, and a reload starts over.
export function takeReturnedSession(): string | null {
  const url = new URL(location.href);
  const sessionId = url.searchParams.get(RETURN_PARAM);
  if (!sessionId) return null;
  url.searchParams.delete(RETURN_PARAM);
  history.replaceState(history.state, '', url);
  return sessionId;
}

async function hasProof(sessionId: string): Promise<boolean> {
  try {
    const res = await fetch(`${getConfig().apiUrl}widget/${encodeURIComponent(sessionId)}/status`);
    return res.ok && Boolean((await res.json()).proof);
  } catch {
    return false;
  }
}

// The session to mount: the verified one the app returned the visitor with, otherwise a new one.
export async function resolveWidgetSession(): Promise<{ sessionId: string; returned: boolean }> {
  const sessionId = takeReturnedSession();
  if (sessionId) {
    restorePosition(sessionId); // Before the wait below, so the page doesn't show its top first.
    if (await hasProof(sessionId)) return { sessionId, returned: true };
  }
  return { ...await createWidgetSession(), returned: false };
}
