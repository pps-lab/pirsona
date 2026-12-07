export interface PirsonaConfig {
  /** Required — identifies the site */
  siteKey: string;
  /** API base URL (defaults to Pirsona's hosted service) */
  apiUrl?: string;
  /** Widget theme */
  theme?: 'light' | 'dark' | 'auto';
  /**
   * Page the Pirsona app sends the visitor to after verifying on iOS. Must be on this page's origin;
   * defaults to the current page. The app opens it in a new tab, where mounting the widget restores
   * the verified state.
   */
  returnUrl?: string;
  /**
   * Send iPhones to the Pirsona App Clip (default true). False keeps phones on the web: the iOS widget
   * and the desktop QR both open the phone page without its redirect to the App Clip.
   */
  appClipRedirect?: boolean;
  /**
   * Callback when user is verified. `returned` is true when the visitor verified in the Pirsona app
   * and came back on a new page, so anything they had open in the original tab isn't here.
   */
  onVerified?: (proof: PirsonaProof, context: { returned: boolean }) => void;
  /** Callback on failure */
  onError?: (error: Error) => void;
}

export interface PirsonaProof {
  token: string;
  expiresAt: number;
}

export interface PirsonaStatus {
  verified: boolean;
  expiresAt?: number;
}

let config: PirsonaConfig | null = null;

export function setConfig(c: PirsonaConfig): void {
  if (!c.siteKey) {
    throw new Error('Pirsona: siteKey is required');
  }
  config = {
    apiUrl: '/',
    theme: 'light',
    ...c,
  };
  // Normalize empty apiUrl to current origin
  if (!config.apiUrl) {
    config.apiUrl = window.location.origin + '/';
  }
  // Ensure trailing slash
  if (!config.apiUrl.endsWith('/')) {
    config.apiUrl += '/';
  }
}

export function getConfig(): PirsonaConfig {
  if (!config) {
    throw new Error('Pirsona: not initialized. Call Pirsona.init() first.');
  }
  return config;
}

export function isInitialized(): boolean {
  return config !== null;
}
