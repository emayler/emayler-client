import {
  MAIL_FRAME_COLLAPSED_MAX_PX,
  MAIL_FRAME_EXPANDED_MAX_PX,
  MAIL_FRAME_MIN_PX,
  MAIL_IFRAME_SANDBOX,
  MAIL_MEASURE_FRAME_SANDBOX,
  PRINT_FRAME_SANDBOX,
  buildMailSrcDoc,
  buildPrintDocument,
  classifyOutboundHref,
  escapeHtmlText,
  estimateMailFrameHeightsPx,
  resolveEffectiveMailFrameHeightsPx,
  resolveMailFrameHeightPx,
  withUnmeasuredSafetyMarginPx,
} from './sandboxed-email';
import { describe, expect, it } from 'vitest';

// Inert synthetic samples only: these strings are asserted as data (escaped /
// classified / denied), never executed or rendered as markup.

describe('reader frame sandbox tokens', () => {
  it('is opaque-origin: no same-origin, scripts, top navigation, or forms', () => {
    const tokens = MAIL_IFRAME_SANDBOX.split(' ');
    expect(tokens).not.toContain('allow-same-origin');
    expect(tokens).not.toContain('allow-scripts');
    expect(tokens).not.toContain('allow-top-navigation');
    expect(tokens).not.toContain('allow-top-navigation-by-user-activation');
    expect(tokens).not.toContain('allow-forms');
    expect(tokens).not.toContain('allow-modals');
    expect(tokens).not.toContain('allow-downloads');
  });

  it('permits only the intentional user-click popup mechanism', () => {
    expect(MAIL_IFRAME_SANDBOX).toBe('allow-popups allow-popups-to-escape-sandbox');
  });

  it('print frame never allows scripts, but allows parent-invoked print', () => {
    const tokens = PRINT_FRAME_SANDBOX.split(' ');
    expect(tokens).not.toContain('allow-scripts');
    // allow-modals is the minimum extra token for print(): without it
    // Chrome silently no-ops print() on sandboxed frames (verified
    // empirically 2026-12-10). Frame content still cannot run scripts.
    expect(PRINT_FRAME_SANDBOX).toBe('allow-same-origin allow-modals');
    expect(tokens).not.toContain('allow-top-navigation');
    expect(tokens).not.toContain('allow-popups');
  });
});

describe('buildMailSrcDoc', () => {
  const body = '<p>Hello</p><img src="data:image/png;base64,AA==" alt="inline">';

  it('pins script-src none and default-src none in the frame document', () => {
    const doc = buildMailSrcDoc({ bodyHtml: body, theme: 'light', loadImages: false });
    expect(doc).toContain("script-src 'none'");
    expect(doc).toContain("default-src 'none'");
    expect(doc).toContain("form-action 'none'");
    expect(doc).toContain(`<body>${body}</body>`);
    expect(doc).not.toContain('<script');
  });

  it('admits remote images only when the existing image rules allow them', () => {
    const blocked = buildMailSrcDoc({ bodyHtml: body, theme: 'light', loadImages: false });
    expect(blocked).toContain('img-src data: blob:;');
    expect(blocked).not.toContain('https:');

    const allowed = buildMailSrcDoc({ bodyHtml: body, theme: 'light', loadImages: true });
    expect(allowed).toContain('img-src data: blob: http: https:;');
  });

  it('marks the theme for scrollbars and native controls', () => {
    expect(buildMailSrcDoc({ bodyHtml: body, theme: 'dark', loadImages: false })).toContain(
      'color-scheme:dark',
    );
    expect(buildMailSrcDoc({ bodyHtml: body, theme: 'light', loadImages: false })).toContain(
      'color-scheme:light',
    );
  });
});

describe('classifyOutboundHref', () => {
  it('allows http/https web links and mailto/tel protocols', () => {
    expect(classifyOutboundHref('https://example.com/x?y=1')).toBe('web');
    expect(classifyOutboundHref('http://example.com')).toBe('web');
    expect(classifyOutboundHref('HTTPS://EXAMPLE.COM')).toBe('web');
    expect(classifyOutboundHref('  https://example.com')).toBe('web');
    expect(classifyOutboundHref('mailto:team@example.com')).toBe('protocol');
    expect(classifyOutboundHref('tel:+15551234567')).toBe('protocol');
  });

  it('rejects every non-allowlisted shape (href is stripped before rendering)', () => {
    expect(classifyOutboundHref('javascript:alert(1)')).toBeNull();
    expect(classifyOutboundHref('JaVaScRiPt:alert(1)')).toBeNull();
    expect(classifyOutboundHref('\u0001javascript:alert(1)')).toBeNull();
    expect(classifyOutboundHref('data:text/html;base64,AA==')).toBeNull();
    expect(classifyOutboundHref('vbscript:msgbox(1)')).toBeNull();
    expect(classifyOutboundHref('file:///etc/hosts')).toBeNull();
    expect(classifyOutboundHref('cid:logo-1')).toBeNull();
    expect(classifyOutboundHref('//example.com/protocol-relative')).toBeNull();
    expect(classifyOutboundHref('/relative/path')).toBeNull();
    expect(classifyOutboundHref('#fragment')).toBeNull();
    expect(classifyOutboundHref('http:example.com')).toBeNull();
    expect(classifyOutboundHref('')).toBeNull();
    expect(classifyOutboundHref(null)).toBeNull();
    expect(classifyOutboundHref(undefined)).toBeNull();
  });
});

describe('resolveMailFrameHeightPx (pure framing policy)', () => {
  const base = { expandedPx: 2000, viewportHeightPx: 900 };
  it('keeps short mail short instead of the old fixed 640px frame', () => {
    expect(
      resolveMailFrameHeightPx({ ...base, collapsedPx: 86, userExpanded: false }),
    ).toBe(86);
    expect(
      resolveMailFrameHeightPx({
        collapsedPx: 86,
        expandedPx: 86,
        userExpanded: true,
        viewportHeightPx: 900,
      }),
    ).toBe(86);
  });

  it('caps long mail at the previous bound min(640px, 75dvh) when collapsed', () => {
    expect(
      resolveMailFrameHeightPx({ ...base, collapsedPx: 2000, userExpanded: false }),
    ).toBe(640);
    expect(
      resolveMailFrameHeightPx({
        collapsedPx: 2000,
        expandedPx: 2000,
        userExpanded: false,
        viewportHeightPx: 400,
      }),
    ).toBe(300);
  });

  it('raises the cap when expanded, still bounded', () => {
    expect(
      resolveMailFrameHeightPx({ ...base, collapsedPx: 2000, userExpanded: true }),
    ).toBe(Math.min(MAIL_FRAME_EXPANDED_MAX_PX, 900 * 0.92));
    expect(
      resolveMailFrameHeightPx({
        collapsedPx: 2000,
        expandedPx: 2000,
        userExpanded: true,
        viewportHeightPx: 3000,
      }),
    ).toBe(MAIL_FRAME_EXPANDED_MAX_PX);
    // Expanded never shrinks below the collapsed cap on short viewports.
    expect(
      resolveMailFrameHeightPx({
        collapsedPx: 2000,
        expandedPx: 2000,
        userExpanded: true,
        viewportHeightPx: 200,
      }),
    ).toBeGreaterThanOrEqual(
      resolveMailFrameHeightPx({
        collapsedPx: 2000,
        expandedPx: 2000,
        userExpanded: false,
        viewportHeightPx: 200,
      }),
    );
  });

  it('clamps empty mail to the minimum and tolerates a missing viewport', () => {
    expect(
      resolveMailFrameHeightPx({ ...base, collapsedPx: 0, userExpanded: false }),
    ).toBe(MAIL_FRAME_MIN_PX);
    expect(
      resolveMailFrameHeightPx({
        collapsedPx: 86,
        expandedPx: 86,
        userExpanded: false,
        viewportHeightPx: 0,
      }),
    ).toBe(86);
    expect(MAIL_FRAME_COLLAPSED_MAX_PX).toBe(640);
  });
});

describe('measurement twin frame sandbox tokens', () => {
    it('is same-origin only: no scripts, popups, forms, navigation, modals, downloads', () => {
      const tokens = MAIL_MEASURE_FRAME_SANDBOX.split(' ');
      expect(MAIL_MEASURE_FRAME_SANDBOX).toBe('allow-same-origin');
      expect(tokens).not.toContain('allow-scripts');
      expect(tokens).not.toContain('allow-popups');
      expect(tokens).not.toContain('allow-forms');
      expect(tokens).not.toContain('allow-top-navigation');
      expect(tokens).not.toContain('allow-modals');
      expect(tokens).not.toContain('allow-downloads');
    });
  });

  describe('resolveEffectiveMailFrameHeightsPx + safety margin', () => {
    it('inflates unmeasured estimates generously (never sizes raw)', () => {
      expect(withUnmeasuredSafetyMarginPx(100)).toBe(196);
      expect(withUnmeasuredSafetyMarginPx(0)).toBe(56);
      for (const px of [40, 86, 200, 640]) {
        expect(withUnmeasuredSafetyMarginPx(px)).toBeGreaterThan(px);
      }
    });

    it('measured heights win over the estimate, uninflated', () => {
      const estimate = { collapsedPx: 86, expandedPx: 86, hasQuotedText: false };
      expect(
        resolveEffectiveMailFrameHeightsPx({
          estimate,
          measuredCollapsedPx: 120,
          measuredExpandedPx: 180,
        }),
      ).toEqual({ collapsedPx: 120, expandedPx: 180 });
    });

    it('falls back to the safety-inflated estimate when measurement is unavailable', () => {
      const estimate = { collapsedPx: 86, expandedPx: 200, hasQuotedText: true };
      expect(
        resolveEffectiveMailFrameHeightsPx({
          estimate,
          measuredCollapsedPx: null,
          measuredExpandedPx: null,
        }),
      ).toEqual({ collapsedPx: 177, expandedPx: 336 });
    });

    it('uses measurement alone when there is no estimate, and null when neither exists', () => {
      expect(
        resolveEffectiveMailFrameHeightsPx({
          estimate: null,
          measuredCollapsedPx: 120,
          measuredExpandedPx: 120,
        }),
      ).toEqual({ collapsedPx: 120, expandedPx: 120 });
      expect(
        resolveEffectiveMailFrameHeightsPx({
          estimate: null,
          measuredCollapsedPx: null,
          measuredExpandedPx: null,
        }),
      ).toBeNull();
    });
  });

describe('estimateMailFrameHeightsPx', () => {
  it('returns null without a DOMParser so callers keep the bounded fallback', () => {
    // The vitest node environment has no DOMParser; the browser harness
    // (sandboxed-email height fixtures) covers the DOM-backed estimator.
    if (typeof DOMParser === 'undefined') {
      expect(estimateMailFrameHeightsPx('<p>hi</p>', 700)).toBeNull();
    }
  });
});

describe('escapeHtmlText', () => {
  it('escapes markup-significant characters', () => {
    expect(escapeHtmlText('<b>&"\'</b>')).toBe('&lt;b&gt;&amp;&quot;&#39;&lt;/b&gt;');
    expect(escapeHtmlText(undefined)).toBe('');
    expect(escapeHtmlText(null)).toBe('');
  });
});

describe('buildPrintDocument', () => {
  it('escapes all metadata: inert markup-shaped values render as text', () => {
    const doc = buildPrintDocument({
      title: 'Print </title><title>x</title>',
      messages: [
        {
          subject: '<img src=x onerror=alert(1)>',
          tags: ['<b>tag</b>'],
          fromText: 'Evil <evil@example.com>',
          toText: 'A & B <a@example.com>',
          dateText: 'Mon <script>alert(1)</script>',
          bodyHtml: '<p>sanitized body</p>',
          attachments: [{ filename: '<svg onload=alert(1)>.pdf', sizeText: '1 MB' }],
        },
      ],
    });
    // Metadata must appear only in escaped form.
    expect(doc).toContain('&lt;img src=x onerror=alert(1)&gt;');
    expect(doc).toContain('&lt;b&gt;tag&lt;/b&gt;');
    expect(doc).toContain('Evil &lt;evil@example.com&gt;');
    expect(doc).toContain('A &amp; B &lt;a@example.com&gt;');
    expect(doc).toContain('&lt;script&gt;alert(1)&lt;/script&gt;');
    expect(doc).toContain('&lt;svg onload=alert(1)&gt;.pdf');
    expect(doc).toContain('&lt;/title&gt;');
    // The sanitized body is the only HTML inserted verbatim.
    expect(doc).toContain('<p>sanitized body</p>');
    // No script element can be introduced via metadata or the print shell.
    expect(doc).not.toContain('<script');
    expect(doc).toContain("script-src 'none'");
  });

  it('does not fetch remote images for print, but keeps inline data images possible', () => {
    const doc = buildPrintDocument({
      title: 't',
      messages: [{ fromText: 'a@b.c', dateText: 'now', bodyHtml: '<p>x</p>' }],
    });
    expect(doc).toContain('img-src data: blob:;');
    expect(doc).not.toContain('img-src data: blob: https:');
  });

  it('renders the subject heading only for the first message and separates the rest', () => {
    const doc = buildPrintDocument({
      title: 't',
      messages: [
        { subject: 'First', fromText: 'a@b.c', dateText: 'd1', bodyHtml: '<p>1</p>' },
        { subject: 'Second', fromText: 'a@b.c', dateText: 'd2', bodyHtml: '<p>2</p>' },
      ],
    });
    expect(doc.match(/<h1 class="email-title">/g)).toHaveLength(1);
    expect(doc).toContain('First');
    expect(doc).not.toContain('>Second<');
  });
});
