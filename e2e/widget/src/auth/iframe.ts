import type { PirsonaProof } from '../core/config';

interface PirsonaIframeConfig {
  apiUrl: string;
  /** Null in relay mode: the widget creates the session itself, from `relay`. */
  sessionId: string | null;
  relay?: { siteKey: string; returnUrl: string; returnedSession: string | null; appClipRedirect: boolean };
  /** Relay mode: the widget has its session. `returned` means it's the verified one from the app. */
  onSession?: (sessionId: string, returned: boolean) => void;
  theme: string;
  onVerified: (proof: PirsonaProof) => void;
  onError: (error: Error) => void;
  /** The widget inside the iframe has loaded its session and painted. */
  onReady?: () => void;
}

export class PirsonaIframe {
  private iframe: HTMLIFrameElement | null = null;
  private frame: HTMLElement | null = null;
  private popup: Window | null = null;
  private qrCard: HTMLElement | null = null;
  private qrPlace: (() => void) | null = null;
  private messageListener: ((e: MessageEvent) => void) | null = null;
  private loadTimeout: ReturnType<typeof setTimeout> | null = null;
  private apiOrigin: string;
  private config: PirsonaIframeConfig;

  constructor(config: PirsonaIframeConfig) {
    this.config = config;
    this.apiOrigin = new URL(config.apiUrl).origin;
  }

  // The widget frame from the Pirsona design system: 380px max x 88px (a 1px border around the
  // iframe, which pads its 74px row by 6px itself so the progress edge can sit on the bottom
  // border). Drawn here in the host page so its shadow isn't clipped by the iframe. The height is
  // constant across states, so the host page never reflows.
  create(): HTMLElement {
    const frame = document.createElement('div');
    frame.className = 'pirsona-frame';
    Object.assign(frame.style, {
      boxSizing: 'border-box', width: '100%', maxWidth: '380px', height: '88px', padding: '0',
      borderRadius: '10px', borderWidth: '1px', borderStyle: 'solid', overflow: 'hidden',
    });
    const paint = () => {
      const dark = this.config.theme === 'dark'
        || (this.config.theme === 'auto' && matchMedia('(prefers-color-scheme: dark)').matches);
      frame.style.background = dark ? '#24211f' : '#ffffff';
      frame.style.borderColor = dark ? '#3a3633' : '#e7e5e4';
      frame.style.boxShadow = dark ? '0 4px 16px rgba(0,0,0,0.35)' : '0 4px 16px rgba(26,24,22,0.06)';
      if (this.iframe) this.iframe.style.colorScheme = dark ? 'dark' : 'light';
    };

    const iframe = document.createElement('iframe');
    iframe.src = this.config.relay
      ? `${this.config.apiUrl}widget?mode=iframe&theme=${this.config.theme}&ohttp=1`
      : `${this.config.apiUrl}widget?session=${this.config.sessionId}&mode=iframe&theme=${this.config.theme}`;
    iframe.allow = 'publickey-credentials-get; publickey-credentials-create';
    iframe.title = 'Pirsona human verification';
    if (this.config.relay) iframe.referrerPolicy = 'no-referrer'; // Whoever serves it doesn't learn the site.
    iframe.style.border = 'none';
    iframe.style.width = '100%';
    iframe.style.height = '86px';
    iframe.style.overflow = 'hidden';
    iframe.style.display = 'block';
    this.iframe = iframe;
    this.frame = frame;
    paint();
    if (this.config.theme === 'auto') matchMedia('(prefers-color-scheme: dark)').addEventListener('change', paint);
    frame.appendChild(iframe);

    this.messageListener = (e: MessageEvent) => this.handleMessage(e);
    window.addEventListener('message', this.messageListener);

    this.loadTimeout = setTimeout(() => {
      this.config.onError(new Error('Widget failed to load'));
    }, 15000);

    return frame;
  }

  private handleMessage(e: MessageEvent): void {
    if (e.origin !== this.apiOrigin) return;
    const { type, data } = e.data || {};

    switch (type) {
      case 'pirsona:frame-ready':
        // Sent to the iframe's origin only, so the site key goes nowhere else.
        if (e.source === this.iframe?.contentWindow && this.config.relay) {
          this.iframe.contentWindow!.postMessage({ type: 'pirsona:init', data: this.config.relay }, this.apiOrigin);
        }
        break;
      case 'pirsona:session':
        this.config.sessionId = data.sessionId;
        this.config.onSession?.(data.sessionId, data.returned);
        break;
      case 'pirsona:ready':
        if (this.loadTimeout) {
          clearTimeout(this.loadTimeout);
          this.loadTimeout = null;
        }
        this.config.onReady?.();
        break;
      case 'pirsona:verified':
        this.config.onVerified(data.proof);
        // Forward to iframe so it shows success state (relevant when popup completed)
        if (this.popup && this.iframe?.contentWindow) {
          this.iframe.contentWindow.postMessage(
            { type: 'pirsona:popup-result', data: { proof: data.proof } },
            this.apiOrigin,
          );
        }
        break;
      case 'pirsona:error':
        this.config.onError(new Error(data.error));
        break;
      case 'pirsona:need-popup':
        this.openPopup(data.sessionId);
        break;
      case 'pirsona:qr':
        if (e.source !== this.iframe?.contentWindow) break;
        if (typeof data?.image === 'string' && data.image.startsWith('data:image/png;base64,')) this.showQr(data.image);
        else this.hideQr();
        break;
    }
  }

  // The phone handoff QR is too small to scan inside the 88px frame, so a large copy floats next to
  // it: below the frame, or above when there's no room, right-aligned with the small one.
  private showQr(image: string): void {
    this.hideQr();
    if (!this.frame) return;
    const dark = this.config.theme === 'dark'
      || (this.config.theme === 'auto' && matchMedia('(prefers-color-scheme: dark)').matches);

    const card = document.createElement('div');
    card.className = 'pirsona-qr';
    card.setAttribute('role', 'dialog');
    card.setAttribute('aria-label', 'Scan with your phone');
    Object.assign(card.style, {
      position: 'fixed', zIndex: '2147483646', boxSizing: 'border-box', width: '252px', padding: '16px 16px 14px',
      borderRadius: '10px', border: '1px solid', background: dark ? '#24211f' : '#ffffff',
      borderColor: dark ? '#3a3633' : '#e7e5e4', color: dark ? '#f4f1ed' : '#1a1816',
      boxShadow: dark ? '0 12px 32px rgba(0,0,0,0.45)' : '0 12px 32px rgba(26,24,22,0.14)',
      font: '400 13px/18px "DM Sans", ui-sans-serif, system-ui, sans-serif', textAlign: 'left',
    });

    const img = document.createElement('img');
    img.src = image;
    img.alt = 'QR code to continue on your phone';
    Object.assign(img.style, {
      display: 'block', width: '220px', height: '220px', borderRadius: '6px', background: '#ffffff', imageRendering: 'pixelated',
    });

    const caption = document.createElement('div');
    caption.textContent = 'Point your phone camera at the code';
    Object.assign(caption.style, { marginTop: '10px', paddingRight: '24px', color: dark ? '#b5aea8' : '#57534e' });

    const close = document.createElement('button');
    close.type = 'button';
    close.setAttribute('aria-label', 'Hide large QR code');
    close.innerHTML = '<svg xmlns="http://www.w3.org/2000/svg" fill="none" viewBox="0 0 24 24" stroke-width="2" stroke="currentColor" width="16" height="16" aria-hidden="true"><path stroke-linecap="round" d="M6 6l12 12M18 6L6 18"/></svg>';
    Object.assign(close.style, {
      position: 'absolute', right: '10px', bottom: '10px', width: '24px', height: '24px', padding: '0', border: '0',
      background: 'none', cursor: 'pointer', color: dark ? '#948d87' : '#736c66', display: 'grid', placeItems: 'center',
    });
    close.addEventListener('click', () => this.hideQr());

    card.append(img, caption, close);
    document.body.appendChild(card);
    this.qrCard = card;

    const place = () => {
      if (!this.frame || !this.qrCard) return;
      const r = this.frame.getBoundingClientRect();
      const h = this.qrCard.offsetHeight, w = this.qrCard.offsetWidth, gap = 8;
      const below = r.bottom + gap + h <= window.innerHeight || r.top - gap - h < 0;
      this.qrCard.style.top = `${below ? r.bottom + gap : r.top - gap - h}px`;
      this.qrCard.style.left = `${Math.max(8, Math.min(r.right - w, window.innerWidth - w - 8))}px`;
    };
    place();
    this.qrPlace = place;
    window.addEventListener('scroll', place, true);
    window.addEventListener('resize', place);
  }

  private hideQr(): void {
    if (this.qrPlace) {
      window.removeEventListener('scroll', this.qrPlace, true);
      window.removeEventListener('resize', this.qrPlace);
      this.qrPlace = null;
    }
    this.qrCard?.remove();
    this.qrCard = null;
  }

  openPopup(sessionId?: string): void {
    const sid = sessionId || this.config.sessionId;
    // In relay mode the id goes in the fragment, which isn't sent to whoever serves the page.
    const url = this.config.relay
      ? `${this.config.apiUrl}widget?mode=popup&theme=${this.config.theme}&action=create&ohttp=1#session=${sid}`
      : `${this.config.apiUrl}widget?session=${sid}&mode=popup&theme=${this.config.theme}&action=create`;
    this.popup = window.open(url, 'pirsona-popup', 'width=420,height=520,popup=yes');
    if (!this.popup) {
      this.config.onError(new Error('Popup blocked. Please allow popups for verification.'));
    }
  }

  destroy(): void {
    this.hideQr();
    if (this.messageListener) {
      window.removeEventListener('message', this.messageListener);
      this.messageListener = null;
    }
    if (this.loadTimeout) {
      clearTimeout(this.loadTimeout);
      this.loadTimeout = null;
    }
    if (this.frame) {
      this.frame.remove();
      this.frame = null;
      this.iframe = null;
    }
    if (this.popup && !this.popup.closed) {
      this.popup.close();
      this.popup = null;
    }
  }
}
