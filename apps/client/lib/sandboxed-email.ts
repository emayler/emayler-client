import Color from 'color';

/**
 * Sandboxed rendering boundary for untrusted email HTML.
 *
 * docs/SECURITY_MODEL.md (T2) is the binding description. Summary of the
 * mechanism implemented here:
 *
 * - The reader frame is `<iframe sandbox="allow-popups
 *   allow-popups-to-escape-sandbox" srcdoc="…">`. It has an opaque origin:
 *   no `allow-same-origin` (the frame document cannot read or call the app,
 *   Tauri IPC, or `window.__TAURI__`), no `allow-scripts` (email-originated
 *   script can never run, even if the Rust sanitizer regresses), no
 *   `allow-top-navigation`, no `allow-forms`, no downloads/modals.
 * - The document delivered via srcdoc carries its own meta CSP
 *   (`default-src 'none'; script-src 'none'; …`) so the boundary does not
 *   depend solely on the embedder policy being inherited by srcdoc.
 * - Before assembly, `prepareEmailHtmlForSandbox` re-validates the
 *   already-Rust-sanitized fragment inside an inert DOMParser document
 *   (DOMParser documents never execute script or fetch subresources):
 *   outbound links are scheme-allowlisted (http/https/mailto/tel),
 *   remote images are stripped unless the existing trust/temp rules allow
 *   them, and unreadable inline text colors are fixed against inline
 *   backgrounds. The reader frame itself is only ever given the resulting
 *   string via srcdoc.
 * - Links: a parent-side click handler cannot exist for an opaque frame
 *   (the parent cannot reach into it), so the controlled mechanism is
 *   build-time allowlisting plus user-click popups
 *   (`allow-popups-to-escape-sandbox`). Schemes outside the allowlist have
 *   their href removed before the frame is built.
 * - Height: the DISPLAYED frame is opaque, so its content height is not
 *   readable by the parent. The reader therefore measures a hidden twin
 *   frame (same srcdoc, `MAIL_MEASURE_FRAME_SANDBOX`): scriptless and
 *   popup/form/navigation-free, same-origin only so the parent can read
 *   its scrollHeight in the real WebView layout (WKWebView font metrics
 *   differ from the parent document's). The twin is never displayed and
 *   its content gets no more privilege than the opaque frame's. A
 *   quoted-text <details> is priced twice in the twin — collapsed
 *   (summary only) and with every <details> opened — because the parent
 *   cannot open it inside the opaque frame; the reader's Expand control
 *   grows the displayed frame to the expanded price. When measurement is
 *   unavailable (access denied, no twin load), `estimateMailFrameHeightsPx`
 *   prices the prepared fragment in an inert DOMParser tree (word-wrap
 *   simulation, UA margins with collapsing, tables, image boxes) and the
 *   estimate is inflated by a generous safety margin — never used raw,
 *   because an under-priced estimate clips body text in the frame.
 *
 * `PRINT_FRAME_SANDBOX` is deliberately different: the print frame is
 * created by the app, contains no scripts (sandbox without `allow-scripts`
 * plus an inner `script-src 'none'` CSP), and needs `allow-same-origin`
 * (so the parent can invoke `contentWindow.print()`) plus `allow-modals`
 * (without it, print() silently no-ops — verified empirically in Chrome).
 */

export const MAIL_IFRAME_SANDBOX = 'allow-popups allow-popups-to-escape-sandbox';

/**
 * Hidden measurement twin for reader-frame height (see mail-content.tsx).
 * Same srcdoc (same CSP: script-src 'none'), but `allow-same-origin` ONLY —
 * no scripts, popups, forms, top navigation, modals, or downloads — so the
 * parent can read the twin's real layout height. The twin is invisible and
 * inert by policy; the displayed frame above stays opaque-origin (T2).
 */
export const MAIL_MEASURE_FRAME_SANDBOX = 'allow-same-origin';

// `allow-modals` is required for the parent-invoked `contentWindow.print()`
// to actually open the print dialog: verified in Chrome 2026-12-10 with an
// isolated local page — without it print() returns silently with no dialog,
// with it the dialog opens (page JS suspends inside print()). It is safe
// here because the frame still lacks `allow-scripts` and pins
// `script-src 'none'`, so frame content cannot raise modals itself; the
// only modal-adjacent action possible is the parent's own print call.
export const PRINT_FRAME_SANDBOX = 'allow-same-origin allow-modals';

export type SandboxEmailTheme = 'light' | 'dark';

/** Escape a value for HTML text/attribute contexts. Pure; used for all print metadata. */
export const escapeHtmlText = (value: string | null | undefined): string =>
  String(value ?? '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');

/** Strip leading characters in the C0 control + space range (U+0000–U+0020). */
const stripLeadingControlOrSpace = (value: string): string => {
  let index = 0;
  while (index < value.length && value.charCodeAt(index) <= 0x20) index++;
  return value.slice(index);
};

export type OutboundLinkKind = 'web' | 'protocol';

/**
 * Classify an href for the controlled outbound-link mechanism.
 * Fail-closed allowlist: only http(s):// and mailto:/tel: survive.
 * Everything else (javascript:, data:, vbscript:, cid:, file:, relative
 * URLs, protocol-relative URLs, fragments, whitespace/control-prefixed
 * spellings) returns null and has its href stripped before rendering.
 */
export const classifyOutboundHref = (
  href: string | null | undefined,
): OutboundLinkKind | null => {
  if (!href) return null;
  const normalized = stripLeadingControlOrSpace(href).toLowerCase();
  if (normalized.startsWith('https://') || normalized.startsWith('http://')) return 'web';
  if (normalized.startsWith('mailto:') || normalized.startsWith('tel:')) return 'protocol';
  return null;
};

const THEME_BODY_COLOR: Record<SandboxEmailTheme, string> = {
  light: '#1a1a1a',
  dark: '#ededed',
};

/** Contrast fallback backgrounds (same defaults the old shadow-DOM path used). */
const THEME_DEFAULT_BACKGROUND: Record<SandboxEmailTheme, string> = {
  light: '#ffffff',
  dark: 'rgb(10,10,10)',
};

const mailFrameCsp = (loadImages: boolean): string =>
  [
    `default-src 'none'`,
    `script-src 'none'`,
    `object-src 'none'`,
    `frame-src 'none'`,
    `form-action 'none'`,
    `base-uri 'none'`,
    // Inline (cid:-resolved data:) images are always allowed. Remote images
    // are admitted by this frame's own policy only when the existing
    // trust/temporary rules allow them. Note the embedder CSP inherited by
    // srcdoc in Tauri builds is stricter (img-src without https:), so in
    // packaged builds remote images stay blocked even when trusted — see
    // SECURITY_MODEL.md limitations. data:/blob: are unaffected.
    `img-src data: blob:${loadImages ? ' http: https:' : ''}`,
    `style-src 'unsafe-inline'`,
    `font-src 'self' data:`,
  ].join('; ');

/**
 * Assemble the full srcdoc document for the reader frame.
 * `bodyHtml` MUST already be sanitized HTML (Rust stage-1 output passed
 * through `prepareEmailHtmlForSandbox`); this builder does not sanitize.
 */
export const buildMailSrcDoc = ({
  bodyHtml,
  theme,
  loadImages,
  expandQuoted = false,
  hideQuotedSummary = false,
}: {
  bodyHtml: string;
  theme: SandboxEmailTheme;
  loadImages: boolean;
  expandQuoted?: boolean;
  hideQuotedSummary?: boolean;
}): string => {
  const renderedBody = expandQuoted
    ? bodyHtml.replace(/<details\b([^>]*\bclass="[^"]*\bquoted-toggle\b[^"]*"[^>]*)>/gi, (m, attrs) =>
        /\bopen\b/i.test(attrs) ? m : `<details open${attrs}>`,
      )
    : bodyHtml;
  return [
    '<!DOCTYPE html>',
    '<html lang="en">',
    '<head>',
    '<meta charset="utf-8">',
    '<meta name="referrer" content="no-referrer">',
    `<meta http-equiv="Content-Security-Policy" content="${mailFrameCsp(loadImages)}">`,
    '<style>',
    `html{background:transparent;color-scheme:${theme};overflow-y:hidden}`,
    `body{margin:0;background:transparent;color:${THEME_BODY_COLOR[theme]};` +
      `font-family:system-ui,-apple-system,"Segoe UI",Roboto,Helvetica,Arial,sans-serif;` +
      `line-height:${isDesignedMail(bodyHtml) ? 'normal' : MAIL_PLAIN_LINE_HEIGHT};` +
      'overflow-wrap:break-word;overflow-y:hidden}',
    'img,table,video{max-width:100%;height:auto}',
    'pre{overflow-x:auto;max-width:100%}',
    'img[data-remote-blocked="true"]{display:none}',
    ...(hideQuotedSummary ? ['details.quoted-toggle>summary{display:none}'] : []),
    '</style>',
    '</head>',
    `<body>${renderedBody}</body>`,
    '</html>',
  ].join('\n');
};

/**
 * Effective inline background for an element in an inert DOMParser tree:
 * nearest ancestor (including self) with an inline background-color,
 * otherwise the theme default. Returns null when nothing parses.
 */
const effectiveInlineBackground = (
  el: HTMLElement,
  theme: SandboxEmailTheme,
): InstanceType<typeof Color> | null => {
  let current: HTMLElement | null = el;
  while (current) {
    const bg = current.style?.getPropertyValue('background-color')?.trim();
    if (bg) {
      try {
        const parsed = Color(bg);
        if (parsed.alpha() >= 1) return parsed.rgb();
      } catch {
        // Unparseable value (e.g. a CSS variable): keep walking up.
      }
    }
    current = current.parentElement;
  }
  try {
    return Color(THEME_DEFAULT_BACKGROUND[theme]);
  } catch {
    return null;
  }
};

/**
 * Prepare already-sanitized email HTML for the opaque reader frame.
 * Runs in an inert DOMParser document (no script execution, no subresource
 * fetches): link allowlisting, remote-image stripping when images are not
 * allowed, and inline-style contrast repair for explicit text colors.
 * Contrast repair is limited to inline styles — an inert document has no
 * computed-style cascade from email <style> elements (documented in
 * SECURITY_MODEL.md).
 */
export const prepareEmailHtmlForSandbox = (
  html: string,
  { theme, loadImages }: { theme: SandboxEmailTheme; loadImages: boolean },
): string => {
  if (typeof DOMParser === 'undefined') return html;

  const doc = new DOMParser().parseFromString(html, 'text/html');

  // `ping` is a tracking fetch fired on click; stage-1 already strips it,
  // and the prepared fragment never keeps it (even for allowlisted hrefs).
  doc.querySelectorAll('a[ping]').forEach((link) => link.removeAttribute('ping'));

  // Flatten any nested `details.quoted-toggle` (e.g. cached messages sanitized
  // before the single-pass quote collapser) so expanding the single outer toggle
  // reveals the entire quoted chain at once.
  let nestedToggle = doc.querySelector('details.quoted-toggle details.quoted-toggle');
  while (nestedToggle) {
    const parent = nestedToggle.parentNode;
    if (!parent) break;
    for (const child of Array.from(nestedToggle.childNodes)) {
      if (child instanceof Element && child.tagName.toLowerCase() === 'summary') continue;
      parent.insertBefore(child, nestedToggle);
    }
    parent.removeChild(nestedToggle);
    nestedToggle = doc.querySelector('details.quoted-toggle details.quoted-toggle');
  }

  doc.querySelectorAll('a[href]').forEach((link) => {
    const kind = classifyOutboundHref(link.getAttribute('href'));
    if (kind) {
      link.setAttribute('target', '_blank');
      link.setAttribute('rel', 'noopener noreferrer');
    } else {
      link.removeAttribute('href');
      link.removeAttribute('target');
    }
  });

  if (!loadImages) {
    doc.querySelectorAll('img').forEach((img) => {
      // A srcset candidate can fetch remotely even when src itself is a
      // data: URI (or absent), so no srcset survives blocked mode.
      img.removeAttribute('srcset');
      const src = stripLeadingControlOrSpace(img.getAttribute('src') ?? '').toLowerCase();
      if (src.startsWith('http://') || src.startsWith('https://') || src.startsWith('//')) {
        img.removeAttribute('src');
        img.setAttribute('data-remote-blocked', 'true');
      }
    });
  }

  doc.querySelectorAll('*').forEach((node) => {
    const el = node as HTMLElement;
    const rawColor = el.style?.getPropertyValue('color')?.trim();
    if (!rawColor || rawColor.startsWith('var(')) return;
    try {
      const textColor = Color(rawColor);
      if (textColor.alpha() === 0) return;
      const effectiveBg = effectiveInlineBackground(el, theme);
      if (!effectiveBg) return;
      const blended =
        textColor.alpha() < 1 ? effectiveBg.mix(textColor, effectiveBg.alpha()) : textColor;
      if (blended.contrast(effectiveBg) < 3.5) {
        const blackContrast = Color('#000000').contrast(effectiveBg);
        const whiteContrast = Color('#ffffff').contrast(effectiveBg);
        el.style.color = blackContrast >= whiteContrast ? '#000000' : '#ffffff';
      }
    } catch {
      // Unparseable color value: leave the declaration untouched.
    }
  });

  // Parsing as a full document relocates a fragment-leading <style> (and
  // any explicit <head> styles in the already-sanitized input) into <head>,
  // so body.innerHTML alone would drop them. Restore only those style
  // elements — never the whole head, which could otherwise resurrect
  // meta/link nodes (refresh, stylesheet fetches) if stage-1 regressed.
  const headStyles = [...(doc.head?.querySelectorAll('style') ?? [])]
    .map((style) => style.outerHTML)
    .join('');
  return headStyles + doc.body.innerHTML;
};

// ---------------------------------------------------------------------------
// Frame height estimation (parent-side, inert — no script, no DOM access
// into the opaque frame)
// ---------------------------------------------------------------------------

/** Previous fixed cap, kept as the collapsed-mode bound for long mail. */
export const MAIL_FRAME_COLLAPSED_MAX_PX = 640;
/** Bound for the user-expanded frame; internal scrolling remains beyond it. */
export const MAIL_FRAME_EXPANDED_MAX_PX = 1600;
/** Smallest frame shown (empty mail still gets a visible, focusable box). */
export const MAIL_FRAME_MIN_PX = 40;

export interface MailFrameHeightEstimate {
  /** Height with every <details> as authored (quoted text collapsed). */
  collapsedPx: number;
  /** Height with every <details> opened (quoted text visible). */
  expandedPx: number;
  /** True when the mail contains a sanitizer <details class="quoted-toggle">. */
  hasQuotedText: boolean;
}

/**
 * Pure framing policy: short mail keeps its estimated height, long mail is
 * capped in collapsed mode exactly as the old fixed `min(640px, 75dvh)`
 * frame was, and the user-expanded mode raises the cap (bounded, with
 * internal frame scrolling beyond it). Testable without a DOM.
 */
export const resolveMailFrameHeightPx = ({
  collapsedPx,
  expandedPx,
  userExpanded,
  viewportHeightPx,
}: {
  collapsedPx: number;
  expandedPx: number;
  userExpanded: boolean;
  viewportHeightPx: number;
}): number => {
  const vh =
    Number.isFinite(viewportHeightPx) && viewportHeightPx > 0 ? viewportHeightPx : 900;
  const collapsedCap = Math.max(
    MAIL_FRAME_MIN_PX,
    Math.min(MAIL_FRAME_COLLAPSED_MAX_PX, vh * 0.75),
  );
  const expandedCap = Math.max(
    collapsedCap,
    Math.min(MAIL_FRAME_EXPANDED_MAX_PX, vh * 0.92),
  );
  const raw = userExpanded ? expandedPx : collapsedPx;
  const cap = userExpanded ? expandedCap : collapsedCap;
  if (!Number.isFinite(raw)) return cap;
  return Math.min(cap, Math.max(MAIL_FRAME_MIN_PX, Math.round(raw)));
};

/**
 * Generous inflation applied to an ESTIMATED height when no real
 * measurement is available. Estimates simulate layout in the parent
 * document and under-price the frame's own rendering (verified in
 * WKWebView: the next body line was sliced by the frame edge), so an
 * unmeasured estimate must never size the frame raw — the failure mode
 * is clipped text, and surplus height is only blank space inside the
 * frame. Real measurements (see resolveEffectiveMailFrameHeightsPx) are
 * used uninflated apart from a couple of px of sub-pixel breathing room.
 */
export const withUnmeasuredSafetyMarginPx = (px: number): number =>
  Math.ceil(Math.max(0, Number.isFinite(px) ? px : 0) * 1.4) + 56;

export interface EffectiveMailFrameHeights {
  /** Height with every <details> as authored (quoted text collapsed). */
  collapsedPx: number;
  /** Height with every <details> opened (quoted text visible). */
  expandedPx: number;
}

/**
 * Combine the inert-DOMParser estimate with real measurements from the
 * hidden twin frame. Measured values win; the estimate only fills gaps
 * (and is safety-inflated whenever it is the source). Returns null when
 * neither source has a height, so callers keep their bounded fallback.
 */
export const resolveEffectiveMailFrameHeightsPx = ({
  estimate,
  measuredCollapsedPx,
  measuredExpandedPx,
}: {
  estimate: MailFrameHeightEstimate | null;
  measuredCollapsedPx: number | null;
  measuredExpandedPx: number | null;
}): EffectiveMailFrameHeights | null => {
  const hasMeasured =
    measuredCollapsedPx !== null &&
    Number.isFinite(measuredCollapsedPx) &&
    measuredCollapsedPx > 0;
  if (!estimate && !hasMeasured) return null;
  const collapsedPx = hasMeasured
    ? Math.ceil(measuredCollapsedPx)
    : withUnmeasuredSafetyMarginPx(estimate!.collapsedPx);
  const expandedCandidates = [
    collapsedPx,
    measuredExpandedPx !== null && Number.isFinite(measuredExpandedPx)
      ? Math.ceil(measuredExpandedPx)
      : null,
    estimate
      ? hasMeasured
        ? estimate.expandedPx
        : withUnmeasuredSafetyMarginPx(estimate.expandedPx)
      : null,
  ].filter((v): v is number => v !== null);
  return { collapsedPx, expandedPx: Math.max(...expandedCandidates) };
};

const MAIL_ESTIMATE_FALLBACK_WIDTH_PX = 680;
/** Chrome's `line-height: normal` for the frame's system-ui stack ≈ 1.15em
 * (measured: 18px at 16px in a real srcdoc frame). */
const MAIL_NORMAL_LINE_HEIGHT = 1.15;
/** Mail that brings its own layout keeps it; plain writing gets the web app's roomier lines. */
const MAIL_PLAIN_LINE_HEIGHT = 1.55;
const isDesignedMail = (html: string): boolean => /<table\b|<style\b/i.test(html);

interface MailEstimateBox {
  height: number;
  marginTop: number;
  marginBottom: number;
  /**
   * Zero-height box whose margins collapse through it: consecutive
   * transparent items and their neighbours share one adjoining margin
   * (e.g. an empty <p> between paragraphs takes no extra space — verified
   * against a real frame, where p/empty-p/p measures 84px, not 118px).
   */
  transparent?: boolean;
}

/**
 * Inherited line-height: a unitless value inherits as a factor, a length
 * inherits as the computed px value (CSS cascade rules). `normal` is
 * approximated as a factor — it is not exact across fonts, but it is what
 * the frame's default stylesheet effectively produces.
 */
type MailLineHeightSpec = { kind: 'factor'; value: number } | { kind: 'px'; value: number };

interface MailEstimateCtx {
  /** Content-box width available to children, px. */
  width: number;
  fontPx: number;
  /** This element's resolved line height, for runs directly inside it. */
  lineHeightPx: number;
  /** Line-height spec descendants inherit unless they set their own. */
  lineHeightSpec: MailLineHeightSpec;
  mode: 'collapsed' | 'expanded';
  /** Present while estimating table cells (from cellpadding). */
  cellPaddingPx?: number;
}

interface MailChildrenEstimate {
  height: number;
  /** First child's top margin escaping this container (pre-collapse). */
  escapeTop: number;
  escapeBottom: number;
  hasContent: boolean;
}

const MAIL_BLOCK_TAGS = new Set([
  'address', 'article', 'aside', 'blockquote', 'dd', 'details', 'div', 'dl', 'dt',
  'fieldset', 'figcaption', 'figure', 'footer', 'form', 'h1', 'h2', 'h3', 'h4', 'h5',
  'h6', 'header', 'hr', 'li', 'main', 'nav', 'ol', 'p', 'pre', 'section', 'summary',
  'table', 'ul',
]);

const MAIL_SKIP_TAGS = new Set(['style', 'script', 'title', 'meta', 'link', 'base']);

const MAIL_FONT_SIZE_KEYWORDS: Record<string, number> = {
  'xx-small': 9, 'x-small': 10, small: 13, medium: 16, large: 18, 'x-large': 24,
  'xx-large': 32,
};

/** UA-sheet vertical margins/fonts: [marginTopEm, marginBottomEm, fontEm]. */
const MAIL_UA_BLOCK: Record<string, [number, number, number]> = {
  p: [1, 1, 1], h1: [0.67, 0.67, 2], h2: [0.83, 0.83, 1.5], h3: [0.83, 0.83, 1.17],
  h4: [1.33, 1.33, 1], h5: [1.67, 1.67, 0.83], h6: [1.67, 1.67, 0.67],
  ul: [1, 1, 1], ol: [1, 1, 1], dl: [1, 1, 1], blockquote: [1, 1, 1], pre: [1, 1, 1],
  figure: [1, 1, 1], hr: [0.5, 0.5, 1],
};

const mailLengthToPx = (
  value: string | null | undefined,
  { fontPx, percentBase }: { fontPx: number; percentBase: number },
): number | null => {
  if (!value) return null;
  const v = value.trim().toLowerCase();
  if (v === 'auto') return null;
  const n = parseFloat(v);
  if (!Number.isFinite(n)) return null;
  if (v.endsWith('px')) return n;
  if (v.endsWith('pt')) return (n * 96) / 72;
  if (v.endsWith('rem')) return n * 16;
  if (v.endsWith('em')) return n * fontPx;
  if (v.endsWith('%')) return (n / 100) * percentBase;
  return n === 0 ? 0 : null;
};

const mailStyleFontPx = (el: HTMLElement, parentPx: number): number => {
  const raw = el.style?.fontSize?.trim().toLowerCase();
  if (!raw) return parentPx;
  if (raw in MAIL_FONT_SIZE_KEYWORDS) return MAIL_FONT_SIZE_KEYWORDS[raw];
  const px = mailLengthToPx(raw, { fontPx: parentPx, percentBase: parentPx });
  return px !== null && px > 0 ? px : parentPx;
};

const mailLineHeightSpec = (
  el: HTMLElement,
  fontPx: number,
  inherited: MailLineHeightSpec,
): MailLineHeightSpec => {
  const raw = el.style?.lineHeight?.trim().toLowerCase();
  if (!raw || raw === 'normal') {
    return raw === 'normal'
      ? { kind: 'factor', value: MAIL_NORMAL_LINE_HEIGHT }
      : inherited;
  }
  if (/^[0-9]*\.?[0-9]+$/.test(raw)) return { kind: 'factor', value: parseFloat(raw) };
  const px = mailLengthToPx(raw, { fontPx, percentBase: fontPx });
  return px !== null && px >= 0 ? { kind: 'px', value: px } : inherited;
};

const mailLineHeightPxFromSpec = (spec: MailLineHeightSpec, fontPx: number): number =>
  spec.kind === 'factor' ? spec.value * fontPx : spec.value;

/** Inline margin/padding longhand in px; undefined when not specified. */
const mailBoxSidePx = (
  el: HTMLElement,
  prop: 'margin-top' | 'margin-bottom' | 'margin-left' | 'margin-right' |
    'padding-top' | 'padding-bottom' | 'padding-left' | 'padding-right',
  ctx: { fontPx: number; width: number },
): number | undefined => {
  const raw = el.style?.getPropertyValue(prop)?.trim();
  if (!raw) return undefined;
  const px = mailLengthToPx(raw, { fontPx: ctx.fontPx, percentBase: ctx.width });
  return px ?? 0;
};

const mailBorderSidePx = (el: HTMLElement, side: 'top' | 'bottom' | 'left' | 'right'): number => {
  const style = el.style?.getPropertyValue(`border-${side}-style`)?.trim().toLowerCase();
  if (!style || style === 'none' || style === 'hidden') return 0;
  const width = el.style?.getPropertyValue(`border-${side}-width`)?.trim();
  const px = width ? mailLengthToPx(width, { fontPx: 16, percentBase: 16 }) : null;
  return px ?? 3;
};

const mailIsHidden = (el: HTMLElement): boolean =>
  el.hidden || el.style?.display?.trim().toLowerCase() === 'none';

const mailIsWideChar = (ch: string): boolean => {
  const c = ch.codePointAt(0) ?? 0;
  return (
    (c >= 0x1100 && c <= 0x115f) || (c >= 0x2e80 && c <= 0xa4cf) ||
    (c >= 0xac00 && c <= 0xd7a3) || (c >= 0xf900 && c <= 0xfaff) ||
    (c >= 0xfe30 && c <= 0xfe6f) || (c >= 0xff00 && c <= 0xff60) ||
    (c >= 0xffe0 && c <= 0xffe6) || (c >= 0x20000 && c <= 0x32fff)
  );
};

/** Average glyph advance in em for the frame's system-ui stack (measured). */
const mailCharWidthEm = (ch: string): number => {
  if (ch === ' ') return 0.3;
  if (mailIsWideChar(ch)) return 0.95;
  if ("ilj.,:;'|!()[]{}".includes(ch)) return 0.34;
  if ('mwMW'.includes(ch)) return 0.82;
  if (ch >= 'A' && ch <= 'Z') return 0.68;
  if (ch >= '0' && ch <= '9') return 0.56;
  return 0.5;
};

const mailTextWidthPx = (text: string, fontPx: number): number => {
  let w = 0;
  for (const ch of text) w += mailCharWidthEm(ch) * fontPx;
  return w;
};

/** Greedy word-wrap line count (the frame sets overflow-wrap: break-word). */
const mailWrappedLineCount = (rawText: string, widthPx: number, fontPx: number): number => {
  const text = rawText.replace(/\s+/g, ' ').trim();
  if (!text) return 0;
  const spaceW = mailCharWidthEm(' ') * fontPx;
  const avail = Math.max(widthPx, fontPx);
  let lines = 1;
  let lineW = 0;
  for (const word of text.split(' ')) {
    const wordW = mailTextWidthPx(word, fontPx);
    if (lineW > 0 && lineW + spaceW + wordW <= avail) {
      lineW += spaceW + wordW;
    } else if (wordW <= avail) {
      if (lineW > 0) lines += 1;
      lineW = wordW;
    } else {
      // Single word longer than the line: it breaks by characters.
      if (lineW > 0) lines += 1;
      let x = 0;
      for (const ch of word) {
        const cw = mailCharWidthEm(ch) * fontPx;
        if (x > 0 && x + cw > avail) {
          lines += 1;
          x = 0;
        }
        x += cw;
      }
      lineW = x;
    }
  }
  return lines;
};

/** Natural pixel size sniffed from a data: image header (PNG/GIF/JPEG). */
const mailDataImageSize = (src: string): { w: number; h: number } | null => {
  try {
    const comma = src.indexOf(',');
    if (comma < 0 || !src.slice(0, comma).includes('base64')) return null;
    const bin = atob(src.slice(comma + 1, comma + 1 + 2200).replace(/\s/g, ''));
    const byte = (i: number) => bin.charCodeAt(i);
    // PNG: IHDR width/height are big-endian uint32 at offsets 16/20.
    if (byte(0) === 0x89 && byte(1) === 0x50) {
      const u32 = (i: number) =>
        ((byte(i) << 24) | (byte(i + 1) << 16) | (byte(i + 2) << 8) | byte(i + 3)) >>> 0;
      const w = u32(16);
      const h = u32(20);
      return w > 0 && h > 0 ? { w, h } : null;
    }
    // GIF: logical screen size is little-endian uint16 at offsets 6/8.
    if (byte(0) === 0x47 && byte(1) === 0x49 && byte(2) === 0x46) {
      const w = byte(6) | (byte(7) << 8);
      const h = byte(8) | (byte(9) << 8);
      return w > 0 && h > 0 ? { w, h } : null;
    }
    // JPEG: scan segments for a start-of-frame marker.
    if (byte(0) === 0xff && byte(1) === 0xd8) {
      let i = 2;
      while (i + 9 < bin.length) {
        if (byte(i) !== 0xff) {
          i += 1;
          continue;
        }
        const marker = byte(i + 1);
        if (marker >= 0xc0 && marker <= 0xcf && marker !== 0xc4 && marker !== 0xc8 && marker !== 0xcc) {
          const h = (byte(i + 5) << 8) | byte(i + 6);
          const w = (byte(i + 7) << 8) | byte(i + 8);
          return w > 0 && h > 0 ? { w, h } : null;
        }
        const len = (byte(i + 2) << 8) | byte(i + 3);
        if (len < 2) return null;
        i += 2 + len;
      }
    }
  } catch {
    return null;
  }
  return null;
};

const mailAttrSize = (el: HTMLElement): { w: number; h: number | null } | null => {
  const rawW = el.getAttribute('width');
  const w = rawW ? parseFloat(rawW) : NaN;
  if (!Number.isFinite(w) || w <= 0) return null;
  const rawH = el.getAttribute('height');
  const h = rawH ? parseFloat(rawH) : NaN;
  return { w, h: Number.isFinite(h) && h > 0 ? h : null };
};

const mailImageBox = (el: HTMLElement, ctx: MailEstimateCtx): MailEstimateBox => {
  const mt = mailBoxSidePx(el, 'margin-top', { fontPx: ctx.fontPx, width: ctx.width }) ?? 0;
  const mb = mailBoxSidePx(el, 'margin-bottom', { fontPx: ctx.fontPx, width: ctx.width }) ?? 0;
  if (el.getAttribute('data-remote-blocked') === 'true') {
    return { height: 0, marginTop: mt, marginBottom: mb };
  }
  const styleW = mailLengthToPx(el.style?.width, { fontPx: ctx.fontPx, percentBase: ctx.width });
  const styleH = mailLengthToPx(el.style?.height, { fontPx: ctx.fontPx, percentBase: ctx.width });
  const attr = mailAttrSize(el);
  let ratio: number | null =
    attr?.w && attr.h ? attr.h / attr.w : null;
  let naturalW: number | null = attr?.w ?? null;
  if (ratio === null) {
    const src = el.getAttribute('src') ?? '';
    const sniffed = src.startsWith('data:image/') ? mailDataImageSize(src) : null;
    if (sniffed) {
      ratio = sniffed.h / sniffed.w;
      naturalW = sniffed.w;
    }
  }
  if (ratio === null && el.tagName.toLowerCase() === 'svg') {
    const viewBox = el.getAttribute('viewbox')?.trim().split(/[\s,]+/).map(Number);
    if (viewBox?.length === 4 && viewBox[2] > 0 && viewBox[3] > 0) {
      ratio = viewBox[3] / viewBox[2];
      naturalW = viewBox[2];
    }
  }
  // The frame stylesheet caps media at max-width: 100%.
  const renderedW = Math.min(
    styleW ?? naturalW ?? ctx.width,
    ctx.width,
  );
  let height: number;
  if (styleH !== null && el.style?.height?.trim().toLowerCase() !== 'auto') {
    height = styleH;
  } else if (ratio !== null) {
    height = renderedW * ratio;
  } else if (naturalW !== null || styleW !== null) {
    // Dimensionless content: reserve a mid-aspect allowance; the bounded
    // frame scrolls / expands if the loaded media is taller.
    height = renderedW * 0.62;
  } else {
    height = Math.min(180, ctx.width * 0.5);
  }
  return { height, marginTop: mt, marginBottom: mb };
};

const mailTableBox = (el: HTMLElement, ctx: MailEstimateCtx): MailEstimateBox => {
  const table = el as unknown as HTMLTableElement;
  const mt = mailBoxSidePx(el, 'margin-top', { fontPx: ctx.fontPx, width: ctx.width }) ?? 0;
  const mb = mailBoxSidePx(el, 'margin-bottom', { fontPx: ctx.fontPx, width: ctx.width }) ?? 0;
  const collapse = el.style?.getPropertyValue('border-collapse')?.trim() === 'collapse';
  const spacingAttr = el.getAttribute('cellspacing');
  const spacing = collapse ? 0 : spacingAttr ? (parseFloat(spacingAttr) || 0) : 2;
  const cellPadAttr = el.getAttribute('cellpadding');
  const attrPad = cellPadAttr ? (parseFloat(cellPadAttr) || 0) : undefined;

  const specifiedW =
    mailLengthToPx(el.style?.width, { fontPx: ctx.fontPx, percentBase: ctx.width }) ??
    (() => {
      const attrW = el.getAttribute('width')?.trim();
      if (!attrW) return null;
      return attrW.endsWith('%')
        ? (parseFloat(attrW) / 100) * ctx.width
        : parseFloat(attrW) || null;
    })();
  const tableW = Math.min(specifiedW ?? ctx.width, ctx.width);

  const rows = [...(table.rows ?? [])];
  // Column widths from the first row that specifies them; the remainder is
  // split evenly. Border-spacing eats spacing*(cols+1) of the table width.
  let totalCols = 0;
  for (const row of rows) {
    let cols = 0;
    for (const cell of row.cells) cols += cell.colSpan || 1;
    totalCols = Math.max(totalCols, cols);
  }
  if (totalCols === 0) return { height: 0, marginTop: mt, marginBottom: mb };
  const colWs: number[] = Array.from({ length: totalCols }, () => NaN);
  const firstRow = rows[0];
  if (firstRow) {
    let col = 0;
    for (const cell of firstRow.cells) {
      const span = cell.colSpan || 1;
      const cellW =
        mailLengthToPx(cell.style?.width, { fontPx: ctx.fontPx, percentBase: tableW }) ??
        (() => {
          const a = cell.getAttribute('width')?.trim();
          if (!a) return null;
          return a.endsWith('%') ? (parseFloat(a) / 100) * tableW : parseFloat(a) || null;
        })();
      if (cellW !== null) {
        for (let k = 0; k < span && col + k < totalCols; k++) colWs[col + k] = cellW / span;
      }
      col += span;
    }
  }
  const specifiedSum = colWs.reduce((s, w) => s + (Number.isFinite(w) ? w : 0), 0);
  const unspecified = colWs.filter((w) => !Number.isFinite(w)).length;
  const share =
    unspecified > 0
      ? Math.max(0, tableW - spacing * (totalCols + 1) - specifiedSum) / unspecified
      : 0;
  for (let i = 0; i < totalCols; i++) if (!Number.isFinite(colWs[i])) colWs[i] = share;

  let height = 0;
  if (table.caption) {
    const capCtx: MailEstimateCtx = { ...ctx, width: tableW };
    const cap = mailEstimateElement(table.caption, capCtx);
    height += cap.marginTop + cap.height + cap.marginBottom;
  }
  for (const row of rows) {
    let rowH = 0;
    let col = 0;
    for (const cell of row.cells) {
      const span = cell.colSpan || 1;
      let cellOuterW = spacing * (span - 1);
      for (let k = 0; k < span && col + k < totalCols; k++) cellOuterW += colWs[col + k];
      col += span;
      const cellEl = cell as unknown as HTMLElement;
      const padL =
        mailBoxSidePx(cellEl, 'padding-left', { fontPx: ctx.fontPx, width: tableW }) ??
        attrPad ?? ctx.cellPaddingPx ?? 0;
      const padR =
        mailBoxSidePx(cellEl, 'padding-right', { fontPx: ctx.fontPx, width: tableW }) ??
        attrPad ?? ctx.cellPaddingPx ?? 0;
      const padT =
        mailBoxSidePx(cellEl, 'padding-top', { fontPx: ctx.fontPx, width: tableW }) ??
        attrPad ?? ctx.cellPaddingPx ?? 0;
      const padB =
        mailBoxSidePx(cellEl, 'padding-bottom', { fontPx: ctx.fontPx, width: tableW }) ??
        attrPad ?? ctx.cellPaddingPx ?? 0;
      const cellFont = mailStyleFontPx(cellEl, ctx.fontPx);
      const cellSpec = mailLineHeightSpec(cellEl, cellFont, ctx.lineHeightSpec);
      const cellCtx: MailEstimateCtx = {
        width: Math.max(0, cellOuterW - padL - padR),
        fontPx: cellFont,
        lineHeightPx: mailLineHeightPxFromSpec(cellSpec, cellFont),
        lineHeightSpec: cellSpec,
        mode: ctx.mode,
      };
      const content = mailEstimateChildren(cellEl, cellCtx);
      // Cell margins never collapse out of the cell: child margins stay in.
      const contentH =
        (content.hasContent ? content.escapeTop + content.height + content.escapeBottom : 0);
      rowH = Math.max(
        rowH,
        mailBorderSidePx(cellEl, 'top') + mailBorderSidePx(cellEl, 'bottom') +
          padT + padB + contentH,
      );
    }
    height += rowH;
  }
  height += spacing * (rows.length + 1);
  return { height, marginTop: mt, marginBottom: mb };
};

const mailEstimateChildren = (
  el: HTMLElement,
  ctx: MailEstimateCtx,
): MailChildrenEstimate => {
  const items: MailEstimateBox[] = [];
  let run = '';
  const flushRun = () => {
    if (!run) return;
    const nbspOnly = !run.replace(/\s/g, '') && run.includes('\u00a0');
    let lines = 0;
    for (const segment of run.split('\n')) {
      lines += mailWrappedLineCount(segment, ctx.width, ctx.fontPx);
    }
    if (lines === 0 && nbspOnly) lines = 1;
    if (lines > 0) {
      items.push({ height: lines * ctx.lineHeightPx, marginTop: 0, marginBottom: 0 });
    } else if (run.includes('\n')) {
      // A lone <br> still occupies a line.
      items.push({ height: ctx.lineHeightPx, marginTop: 0, marginBottom: 0 });
    }
    run = '';
  };
  const walk = (node: ChildNode) => {
    if (node.nodeType === 3) {
      run += node.textContent ?? '';
      return;
    }
    if (node.nodeType !== 1) return;
    const child = node as HTMLElement;
    const tag = child.tagName.toLowerCase();
    if (MAIL_SKIP_TAGS.has(tag) || mailIsHidden(child)) return;
    if (tag === 'br') {
      run += '\n';
      return;
    }
    if (tag === 'img' || tag === 'video' || tag === 'svg') {
      flushRun();
      items.push(mailImageBox(child, ctx));
      return;
    }
    if (MAIL_BLOCK_TAGS.has(tag)) {
      flushRun();
      items.push(mailEstimateElement(child, ctx));
      return;
    }
    // Inline element: keep accumulating its text into the current run
    // (images/links inside it still break the run correctly).
    for (const inner of child.childNodes) walk(inner);
  };
  for (const child of el.childNodes) walk(child);
  flushRun();

  // Margin collapsing: adjoining margins merge to their max, and margins
  // of transparent (empty, zero-height) items merge into the same
  // adjoining run instead of creating separate gaps.
  let height = 0;
  let escapeTop = 0;
  let pending = 0;
  let started = false;
  let hasContent = false;
  for (const item of items) {
    if (item.transparent) {
      pending = Math.max(pending, item.marginTop, item.marginBottom);
      continue;
    }
    if (item.height > 0) hasContent = true;
    if (!started) {
      escapeTop = Math.max(pending, item.marginTop);
      started = true;
    } else {
      height += Math.max(pending, item.marginTop);
    }
    height += item.height;
    pending = item.marginBottom;
  }
  if (!started) escapeTop = pending;
  return { height, escapeTop, escapeBottom: pending, hasContent };
};

const mailEstimateElement = (el: HTMLElement, ctx: MailEstimateCtx): MailEstimateBox => {
  const tag = el.tagName.toLowerCase();
  const ua = MAIL_UA_BLOCK[tag];
  // UA heading/list fonts scale from the parent font; an inline font-size
  // wins over the UA sheet. Margins below are ems of the element's own font.
  const fontPx = tag === 'pre' && !el.style?.fontSize
    ? 13
    : ua && !el.style?.fontSize
      ? ctx.fontPx * ua[2]
      : mailStyleFontPx(el, ctx.fontPx);
  const lhSpec = mailLineHeightSpec(el, fontPx, ctx.lineHeightSpec);
  const lineHeightPx = mailLineHeightPxFromSpec(lhSpec, fontPx);
  const side = (prop: Parameters<typeof mailBoxSidePx>[1], fallback: number) =>
    mailBoxSidePx(el, prop, { fontPx, width: ctx.width }) ?? fallback;
  let marginTop = side('margin-top', ua ? ua[0] * fontPx : 0);
  let marginBottom = side('margin-bottom', ua ? ua[1] * fontPx : 0);
  // UA horizontal margins/padding that narrow the content box.
  let marginLeft = side('margin-left', tag === 'blockquote' || tag === 'figure' ? 40 : tag === 'dd' ? 40 : 0);
  let marginRight = side('margin-right', tag === 'blockquote' || tag === 'figure' ? 40 : 0);
  const paddingLeft = side('padding-left', tag === 'ul' || tag === 'ol' ? 40 : 0);
  const paddingRight = side('padding-right', 0);
  const paddingTop = side('padding-top', 0);
  const paddingBottom = side('padding-bottom', 0);
  const borderTop = mailBorderSidePx(el, 'top');
  const borderBottom = mailBorderSidePx(el, 'bottom');
  const borderLeft = mailBorderSidePx(el, 'left');
  const borderRight = mailBorderSidePx(el, 'right');

  if (tag === 'hr') {
    return { height: 2 + borderTop + borderBottom, marginTop, marginBottom };
  }
  if (tag === 'img' || tag === 'video' || tag === 'svg') {
    return mailImageBox(el, ctx);
  }
  if (tag === 'table') {
    return mailTableBox(el, ctx);
  }
  if (tag === 'pre') {
    const text = (el.textContent ?? '').replace(/^\n/, '');
    const lines = Math.max(1, text.split('\n').length);
    return {
      height: lines * lineHeightPx + paddingTop + paddingBottom + borderTop + borderBottom,
      marginTop,
      marginBottom,
    };
  }
  if (tag === 'details' && ctx.mode === 'collapsed' && !el.hasAttribute('open')) {
    const summary = [...el.children].find((c) => c.tagName.toLowerCase() === 'summary');
    const summaryBox = summary
      ? mailEstimateElement(summary as HTMLElement, { ...ctx, fontPx })
      : { height: lineHeightPx, marginTop: 0, marginBottom: 0 };
    return {
      height: summaryBox.height + paddingTop + paddingBottom + borderTop + borderBottom,
      marginTop: Math.max(marginTop, summaryBox.marginTop),
      marginBottom,
    };
  }

  // Content width: an explicit width wins over the containing block.
  const specifiedW = mailLengthToPx(el.style?.width, {
    fontPx,
    percentBase: ctx.width,
  });
  const contentWidth = Math.max(
    0,
    (specifiedW ?? ctx.width - marginLeft - marginRight) -
      paddingLeft - paddingRight - borderLeft - borderRight,
  );
  const childCtx: MailEstimateCtx = {
    width: contentWidth,
    fontPx,
    lineHeightPx,
    lineHeightSpec: lhSpec,
    mode: ctx.mode,
    cellPaddingPx: ctx.cellPaddingPx,
  };

  const children = mailEstimateChildren(el, childCtx);
  let contentHeight = children.height;
  let effectiveTop = marginTop;
  let effectiveBottom = marginBottom;
  if (paddingTop + borderTop > 0) contentHeight += children.escapeTop;
  else effectiveTop = Math.max(marginTop, children.escapeTop);
  if (paddingBottom + borderBottom > 0) contentHeight += children.escapeBottom;
  else effectiveBottom = Math.max(marginBottom, children.escapeBottom);
  contentHeight += paddingTop + paddingBottom + borderTop + borderBottom;

  const specifiedH = mailLengthToPx(el.style?.height, {
    fontPx,
    percentBase: ctx.width,
  });
  if (specifiedH !== null && el.style?.height?.trim().toLowerCase() !== 'auto') {
    contentHeight = Math.max(
      contentHeight,
      specifiedH + paddingTop + paddingBottom + borderTop + borderBottom,
    );
  }
  const minH = mailLengthToPx(el.style?.minHeight, {
    fontPx,
    percentBase: ctx.width,
  });
  if (minH !== null) {
    contentHeight = Math.max(
      contentHeight,
      minH + paddingTop + paddingBottom + borderTop + borderBottom,
    );
  }
  // An empty, unpadded block collapses through itself: it contributes no
  // height and a single adjoining margin to its siblings.
  if (
    contentHeight === 0 &&
    paddingTop + paddingBottom + borderTop + borderBottom === 0 &&
    specifiedH === null
  ) {
    const merged = Math.max(effectiveTop, effectiveBottom);
    return { height: 0, marginTop: merged, marginBottom: merged, transparent: true };
  }
  return { height: contentHeight, marginTop: effectiveTop, marginBottom: effectiveBottom };
};

/**
 * Estimate the reader frame height for a prepared mail fragment without
 * putting any of it in the parent document: the fragment is parsed in an
 * inert DOMParser tree (no scripts run, nothing is fetched or laid out in
 * the app) and priced with a word-wrap/block-layout simulation calibrated
 * against the frame's own stylesheet. This is an estimate by necessity —
 * email <style> cascades and late-loading dimensionless images can exceed
 * it — so the frame always keeps internal scrolling, and the caller bounds
 * the result and offers expand for taller-than-estimated content.
 *
 * Returns null when no DOMParser exists (non-browser runtimes), so callers
 * can fall back to a fixed bounded height.
 */
export const estimateMailFrameHeightsPx = (
  preparedHtml: string,
  containerWidthPx?: number,
): MailFrameHeightEstimate | null => {
  if (typeof DOMParser === 'undefined') return null;
  try {
    const width =
      containerWidthPx !== undefined &&
      Number.isFinite(containerWidthPx) &&
      containerWidthPx > 0
        ? containerWidthPx
        : MAIL_ESTIMATE_FALLBACK_WIDTH_PX;
    const doc = new DOMParser().parseFromString(preparedHtml, 'text/html');
    const body = doc.body;
    if (!body) return null;
    const baseLineHeight = isDesignedMail(preparedHtml) ? MAIL_NORMAL_LINE_HEIGHT : MAIL_PLAIN_LINE_HEIGHT;
    const hasQuotedText = !!body.querySelector('details.quoted-toggle');
    const price = (mode: 'collapsed' | 'expanded'): number => {
      const ctx: MailEstimateCtx = {
        width,
        fontPx: 16,
        lineHeightPx: 16 * baseLineHeight,
        lineHeightSpec: { kind: 'factor', value: baseLineHeight },
        mode,
      };
      const children = mailEstimateChildren(body, ctx);
      if (!children.hasContent) return 0;
      // Margins collapsing through <body> still occupy frame scroll height
      // (verified: a lone <p> measures 16+18+16 in a real frame).
      return Math.ceil(children.escapeTop + children.height + children.escapeBottom) + 2;
    };
    const collapsedPx = price('collapsed');
    const expandedPx = Math.max(collapsedPx, price('expanded'));
    return { collapsedPx, expandedPx, hasQuotedText };
  } catch {
    return null;
  }
};

// ---------------------------------------------------------------------------
// Safe printing
// ---------------------------------------------------------------------------

export interface PrintMessage {
  /** Rendered as the heading for the first message only (matches prior behavior). */
  subject?: string | null;
  tags?: string[];
  fromText: string;
  toText?: string;
  ccText?: string;
  bccText?: string;
  dateText: string;
  /** Sanitized HTML body (Rust stage-1 output and/or DOMPurify). Inserted as HTML. */
  bodyHtml: string;
  attachments?: { filename: string; sizeText?: string }[];
}

const PRINT_CSS = `
*{margin:0;padding:0;box-sizing:border-box}
body{font-family:Arial,sans-serif;line-height:1.5;color:#333;background:#fff;padding:20px;font-size:12px}
.email-container{max-width:100%;margin:0 auto;background:#fff}
.email-header{margin-bottom:25px}
.email-title{font-size:18px;font-weight:bold;color:#000;margin-bottom:15px;word-wrap:break-word}
.meta-row{margin-bottom:5px;display:flex;align-items:flex-start}
.meta-label{font-weight:bold;min-width:60px;color:#333;margin-right:10px}
.meta-value{flex:1;word-wrap:break-word;color:#333}
.separator{width:100%;height:1px;background:#ddd;margin:20px 0}
.email-content{word-wrap:break-word;overflow-wrap:break-word;font-size:12px;line-height:1.6}
.email-content img{max-width:100% !important;height:auto !important;display:block;margin:10px 0}
.email-content table{width:100%;border-collapse:collapse;margin:10px 0}
.email-content td,.email-content th{padding:6px;text-align:left;font-size:11px}
.email-content a{color:#0066cc;text-decoration:underline}
.attachments-section{margin-top:25px}
.attachments-title{font-size:14px;font-weight:bold;color:#000;margin-bottom:10px}
.attachment-item{margin-bottom:5px;font-size:11px;padding:3px 0}
.label-badge{display:inline-block;padding:2px 6px;background:#f5f5f5;color:#333;font-size:10px;margin-right:5px;margin-bottom:3px}
@media print{
body{margin:0;padding:15px;font-size:11px;-webkit-print-color-adjust:exact;print-color-adjust:exact}
.email-container{max-width:none;width:100%}
.separator{background:#000 !important}
.email-content a{color:#000 !important}
.label-badge{background:#f0f0f0 !important;border:1px solid #ccc}
*{border:none !important;box-shadow:none !important}
.email-header{page-break-after:avoid}
.attachments-section{page-break-inside:avoid}
}
@page{margin:0.5in;size:A4}
`.trim();

const PRINT_CSP =
  "default-src 'none'; script-src 'none'; object-src 'none'; frame-src 'none'; " +
  "form-action 'none'; base-uri 'none'; img-src data: blob:; style-src 'unsafe-inline'; font-src 'self' data:";

const printMetaRow = (label: string, value: string | undefined): string =>
  value
    ? `<div class="meta-row"><span class="meta-label">${label}:</span><span class="meta-value">${escapeHtmlText(value)}</span></div>`
    : '';

/**
 * Build a complete printable document. Every metadata value (subject, tags,
 * addresses, dates, attachment names) is escaped as text; only `bodyHtml`
 * (which the caller must supply sanitized) is inserted as HTML. Remote
 * images are not fetched for print (img-src data:/blob: only; cid:-resolved
 * inline images carried as data: URIs still print).
 */
export const buildPrintDocument = ({
  title,
  messages,
}: {
  title: string;
  messages: PrintMessage[];
}): string => {
  const body = messages
    .map((message, index) => {
      const tags =
        message.tags && message.tags.length > 0
          ? `<div class="labels-section">${message.tags
              .map((tag) => `<span class="label-badge">${escapeHtmlText(tag)}</span>`)
              .join('')}</div>`
          : '';
      const attachments =
        message.attachments && message.attachments.length > 0
          ? `<div class="attachments-section"><h2 class="attachments-title">Attachments (${message.attachments.length})</h2>${message.attachments
              .map(
                (attachment) =>
                  `<div class="attachment-item"><span class="attachment-name">${escapeHtmlText(attachment.filename)}</span>${
                    attachment.sizeText
                      ? ` - <span class="attachment-size">${escapeHtmlText(attachment.sizeText)}</span>`
                      : ''
                  }</div>`,
              )
              .join('')}</div>`
          : '';
      return [
        '<div class="email-container">',
        '<div class="email-header">',
        index === 0
          ? `<h1 class="email-title">${escapeHtmlText(message.subject || 'No Subject')}</h1>`
          : '',
        tags,
        '<div class="email-meta">',
        printMetaRow('From', message.fromText),
        printMetaRow('To', message.toText),
        printMetaRow('CC', message.ccText),
        printMetaRow('BCC', message.bccText),
        printMetaRow('Date', message.dateText),
        '</div></div>',
        '<div class="separator"></div>',
        `<div class="email-body"><div class="email-content">${message.bodyHtml}</div></div>`,
        attachments,
        '</div>',
        index < messages.length - 1 ? '<div class="separator"></div>' : '',
      ].join('\n');
    })
    .join('\n');

  return [
    '<!DOCTYPE html>',
    '<html lang="en">',
    '<head>',
    '<meta charset="utf-8">',
    `<meta http-equiv="Content-Security-Policy" content="${PRINT_CSP}">`,
    `<title>${escapeHtmlText(title)}</title>`,
    `<style>${PRINT_CSS}</style>`,
    '</head>',
    `<body>${body}</body>`,
    '</html>',
  ].join('\n');
};

/**
 * Print a document produced by `buildPrintDocument`.
 *
 * In the Tauri app this delegates to the Rust `print_html` command
 * (offscreen script-disabled WKWebView + NSPrintOperation): 
 * `window.print()` is a silent no-op in WKWebView on macOS, so the old
 * iframe-only path did nothing in the packaged app. In a plain browser
 * it falls back to a disposable sandboxed frame: the frame allows
 * same-origin access (parent → frame only, for `print()`) plus
 * `allow-modals` (required for print() to open the dialog at all), but
 * never scripts: the sandbox token list has no `allow-scripts`, and
 * the document's own CSP pins `script-src 'none'`. Metadata reaches
 * either path only as escaped text and the body only as sanitized HTML
 * (see `buildPrintDocument`), so email content cannot influence the
 * parent document even though the fallback frame is same-origin.
 */
export const printHtmlDocument = async (html: string): Promise<void> => {
  if (typeof document === 'undefined') return;

  // Native app: window.print() is a silent no-op inside WKWebView on
  // macOS, so route the (already sanitized) document to the Rust
  // print_html command, which loads it into an offscreen WKWebView
  // with JavaScript disabled and runs a real NSPrintOperation modal.
  // Detection mirrors the tauriLink in @emayl/contract.
  const tauriGlobals = globalThis as unknown as {
    __TAURI_INTERNALS__?: { invoke?: (cmd: string, args?: Record<string, unknown>) => Promise<unknown> };
    __TAURI__?: { core?: { invoke?: (cmd: string, args?: Record<string, unknown>) => Promise<unknown> } };
  };
  const invoke = tauriGlobals.__TAURI_INTERNALS__?.invoke ?? tauriGlobals.__TAURI__?.core?.invoke;
  if (invoke) {
    await invoke('print_html', { html });
    return;
  }

  // Browser fallback (dev/headless Chrome): the disposable sandboxed
  // iframe below, whose print() does open a dialog outside WKWebView.

  const frame = document.createElement('iframe');
  frame.setAttribute('sandbox', PRINT_FRAME_SANDBOX);
  frame.setAttribute('aria-hidden', 'true');
  frame.title = 'Print preview';
  frame.style.cssText = 'position:absolute;top:-9999px;left:-9999px;width:0;height:0;border:none';

  const cleanup = () => frame.remove();
  frame.onload = () => {
    window.setTimeout(() => {
      try {
        frame.contentWindow?.focus();
        frame.contentWindow?.print();
      } catch (error) {
        console.error('Error during print:', error);
      }
      window.setTimeout(cleanup, 1000);
    }, 250);
  };

  document.body.appendChild(frame);
  frame.srcdoc = html;
};
