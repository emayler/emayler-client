import {
  emailContentQueryOptions,
  resolveEmailContentTheme,
  shouldLoadEmailImages,
} from '@/lib/email-content-query';
import {
  MAIL_IFRAME_SANDBOX,
  MAIL_MEASURE_FRAME_SANDBOX,
  buildMailSrcDoc,
  estimateMailFrameHeightsPx,
  prepareEmailHtmlForSandbox,
  resolveEffectiveMailFrameHeightsPx,
} from '@/lib/sandboxed-email';
import { shouldRestoreBodyFocus, type PointerPoint } from '@/lib/mail-body-focus';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { markThreadBodyPainted, markThreadContentCache } from '@/lib/perf';
import { useEffect, useId, useMemo, useRef, useState, useCallback, type SyntheticEvent } from 'react';
import { Image as ImageIcon } from 'lucide-react';
import { defaultUserSettings } from '@emayl/contract';
import { useTRPC } from '@/providers/query-provider';
import { getMailTimezone } from '@/lib/timezones';
import { useSettings } from '@/hooks/use-settings';
import { m } from '@/paraglide/messages';
import { useTheme } from 'next-themes';
import { cn } from '@/lib/utils';
import { toast } from 'sonner';

interface MailContentProps {
  id: string;
  html: string;
  senderEmail: string;
  /** Used only for thread-open perf instrumentation. */
  threadId?: string;
}

/**
 * Render one email body inside a sandboxed, opaque-origin iframe (srcdoc).
 *
 * The body arrives here already sanitized by the Rust stage-1 pipeline
 * (mail.processEmailContent); `prepareEmailHtmlForSandbox` re-validates
 * links/images/colors in an inert DOMParser document, and the frame
 * document additionally pins script-src 'none' via its own CSP. The parent
 * cannot read the frame DOM: outbound links are therefore governed at
 * build time (scheme allowlist) plus user-click popups only. Frame height
 * is measured for real in a hidden, scriptless measurement twin frame
 * (same srcdoc, `allow-same-origin` only for the twin) whose layout runs
 * in the actual WebView — the parent-side `estimateMailFrameHeightsPx`
 * simulation under-prices WKWebView rendering and clipped body text, so
 * it now serves only as the safety-inflated fallback when measurement is
 * unavailable. Short mail gets a short frame, long mail keeps the old
 * bounded cap with internal scrolling, and quote-expanded content is
 * reachable through the in-parent Expand control. See
 * docs/SECURITY_MODEL.md (T2) and lib/sandboxed-email.ts.
 */
export function MailContent({ id, html, senderEmail, threadId }: MailContentProps) {
  const { data, refetch } = useSettings();
  const queryClient = useQueryClient();
  const isTrustedSender = useMemo(
    () => shouldLoadEmailImages(data?.settings, senderEmail),
    [data?.settings, senderEmail],
  );
  const [cspViolation, setCspViolation] = useState(false);
  const [temporaryImagesEnabled, setTemporaryImagesEnabled] = useState(false);
  const { resolvedTheme } = useTheme();
  const trpc = useTRPC();

  const { mutateAsync: saveUserSettings } = useMutation({
    ...trpc.settings.save.mutationOptions(),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: trpc.settings.get.queryKey() });
    },
  });

  const { mutateAsync: trustSender } = useMutation({
    mutationFn: async () => {
      const existingSettings = data?.settings ?? {
        ...defaultUserSettings,
        timezone: getMailTimezone(),
      };

      const { success } = await saveUserSettings({
        ...existingSettings,
        trustedSenders: data?.settings?.trustedSenders
          ? data.settings.trustedSenders.concat(senderEmail)
          : [senderEmail],
      });

      if (!success) {
        throw new Error('Failed to trust sender');
      }
    },
    onSuccess: () => {
      refetch();
    },
    onError: () => {
      toast.error(m['common.mailDisplay.failedToTrustSender']());
    },
  });

  const { mutateAsync: processEmailContent } = useMutation(
    trpc.mail.processEmailContent.mutationOptions(),
  );

  // Follow the painted theme (the <html> class), not React state alone:
  // resolvedTheme can desync from the class (external class toggles, the
  // async settings->theme sync), which builds the frame with the opposite
  // theme's text color — #ededed on a light pane renders near-invisible.
  // The applied class is the ground truth; observe it directly.
  const [htmlDark, setHtmlDark] = useState<boolean | null>(null);
  useEffect(() => {
    const root = document.documentElement;
    const sync = () => setHtmlDark(root.classList.contains('dark'));
    sync();
    const observer = new MutationObserver(sync);
    observer.observe(root, { attributes: true, attributeFilter: ['class'] });
    return () => observer.disconnect();
  }, []);
  const theme: 'light' | 'dark' =
    htmlDark === null
      ? resolveEmailContentTheme(resolvedTheme)
      : htmlDark
        ? 'dark'
        : 'light';
  const loadImages = isTrustedSender || temporaryImagesEnabled;

  const contentQueryOptions = emailContentQueryOptions({
    messageId: id,
    html,
    shouldLoadImages: loadImages,
    theme,
    process: processEmailContent,
  });

  // Record (once, at mount) whether the list-row prefetch already warmed this body.
  const [initialContentCacheHit] = useState(
    () => queryClient.getQueryData(contentQueryOptions.queryKey) !== undefined,
  );
  useEffect(() => {
    markThreadContentCache(threadId, initialContentCacheHit);
  }, [threadId, initialContentCacheHit]);

  const { data: processedData } = useQuery(contentQueryOptions);

  useEffect(() => {
    if (processedData?.hasBlockedImages) {
      setCspViolation(true);
    }
  }, [processedData]);

  useEffect(() => {
    if (isTrustedSender || temporaryImagesEnabled) {
      setCspViolation(false);
    }
  }, [isTrustedSender, temporaryImagesEnabled]);

  const [frameExpanded, setFrameExpanded] = useState(false);
  useEffect(() => {
    setFrameExpanded(false);
  }, [id]);
  const frameId = useId();

  const preparedHtml = useMemo(() => {
    if (!processedData) return null;
    return prepareEmailHtmlForSandbox(processedData.html, { theme, loadImages });
  }, [processedData, theme, loadImages]);

  const srcDoc = useMemo(() => {
    if (preparedHtml === null) return null;
    return buildMailSrcDoc({
      bodyHtml: preparedHtml,
      theme,
      loadImages,
      hideQuotedSummary: true,
      expandQuoted: false,
    });
  }, [preparedHtml, theme, loadImages]);

  const displaySrcDoc = useMemo(() => {
    if (preparedHtml === null) return null;
    return buildMailSrcDoc({
      bodyHtml: preparedHtml,
      theme,
      loadImages,
      hideQuotedSummary: true,
      expandQuoted: frameExpanded,
    });
  }, [preparedHtml, theme, loadImages, frameExpanded]);

  // Price the frame for the width the reader pane actually has; the
  // estimate is recomputed (bucketed to 8px to avoid churn) on reflow,
  // e.g. resize or the 390px layout. The hidden measurement twin is
  // sized to the same width, so its measured height tracks re-wrapping.
  const containerRef = useRef<HTMLDivElement | null>(null);
  const [containerWidthPx, setContainerWidthPx] = useState<number | undefined>(undefined);
  useEffect(() => {
    const node = containerRef.current;
    if (!node || typeof ResizeObserver === 'undefined') return;
    const measure = () => {
      // Price at the iframe's content-box width: the wrapper's own
      // horizontal padding (px-4) is not available to the frame.
      const style = getComputedStyle(node);
      const padX =
        (parseFloat(style.paddingLeft) || 0) + (parseFloat(style.paddingRight) || 0);
      const w = Math.max(
        0,
        Math.round(((node.getBoundingClientRect().width - padX) / 8)) * 8,
      );
      setContainerWidthPx((prev) => (prev === w ? prev : w));
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(node);
    return () => observer.disconnect();
  }, []);

  const heightEstimate = useMemo(
    () =>
      preparedHtml === null
        ? null
        : estimateMailFrameHeightsPx(preparedHtml, containerWidthPx),
    [preparedHtml, containerWidthPx],
  );

  // Real measurement: the displayed frame is opaque-origin (T2), so its
  // height is read from a hidden twin frame rendering the same srcdoc
  // with `allow-same-origin` only (no scripts/popups/forms/navigation).
  // Until the twin loads (or if access is denied), the safety-inflated
  // estimate sizes the frame, so the body is never clipped mid-switch.
  const measureFrameRef = useRef<HTMLIFrameElement | null>(null);
  const measureObserverRef = useRef<ResizeObserver | null>(null);
  const measureExpandedDeltaRef = useRef(0);
  const [measuredHeights, setMeasuredHeights] = useState<{
    collapsedPx: number;
    expandedPx: number;
  } | null>(null);

  const readMeasuredHeightPx = useCallback((doc: Document): number | null => {
    try {
      const candidates = [
        doc.documentElement?.scrollHeight,
        doc.body?.scrollHeight,
        doc.body?.getBoundingClientRect().height,
      ];
      const values = candidates.filter(
        (v): v is number => typeof v === 'number' && Number.isFinite(v) && v > 0,
      );
      if (!values.length) return null;
      // +2px breathing room so sub-pixel rounding can never slice a line.
      return Math.ceil(Math.max(...values)) + 2;
    } catch {
      return null;
    }
  }, []);

  const applyMeasuredCollapsed = useCallback(
    (doc: Document) => {
      // Ignore callbacks from a twin that a newer srcdoc has replaced.
      try {
        const current = measureFrameRef.current?.contentDocument;
        if (current && current !== doc) return;
      } catch {
        return;
      }
      const h = readMeasuredHeightPx(doc);
      if (h === null) return;
      setMeasuredHeights((prev) => {
        const next = {
          collapsedPx: h,
          expandedPx: Math.max(h, h + measureExpandedDeltaRef.current),
        };
        return prev?.collapsedPx === next.collapsedPx &&
          prev?.expandedPx === next.expandedPx
          ? prev
          : next;
      });
    },
    [readMeasuredHeightPx],
  );

  useEffect(() => {
    setMeasuredHeights(null);
    measureExpandedDeltaRef.current = 0;
  }, [srcDoc]);

  useEffect(
    () => () => {
      measureObserverRef.current?.disconnect();
      measureObserverRef.current = null;
    },
    [],
  );

  // Width changes re-wrap the twin; re-measure at the new width even if
  // its ResizeObserver does not fire in this WebView.
  useEffect(() => {
    let doc: Document | null = null;
    try {
      doc = measureFrameRef.current?.contentDocument ?? null;
    } catch {
      doc = null;
    }
    if (doc) applyMeasuredCollapsed(doc);
  }, [containerWidthPx, applyMeasuredCollapsed]);

  const handleMeasureFrameLoad = useCallback(
    (event: SyntheticEvent<HTMLIFrameElement>) => {
      const frame = event.currentTarget;
      let doc: Document | null = null;
      try {
        doc = frame.contentDocument;
      } catch {
        doc = null;
      }
      if (!doc) return;
      measureObserverRef.current?.disconnect();
      measureObserverRef.current = null;
      const collapsedPx = readMeasuredHeightPx(doc);
      if (collapsedPx === null) return;
      // Expanded price: open every <details> in the twin (the opaque
      // displayed frame cannot be opened from the parent), measure, restore.
      let expandedPx = collapsedPx;
      try {
        const details = Array.from(doc.querySelectorAll('details'));
        if (details.length) {
          const wasOpen = details.map((d) => d.open);
          details.forEach((d) => {
            d.open = true;
          });
          expandedPx = Math.max(collapsedPx, readMeasuredHeightPx(doc) ?? collapsedPx);
          details.forEach((d, i) => {
            d.open = wasOpen[i] ?? false;
          });
        }
      } catch {
        expandedPx = collapsedPx;
      }
      measureExpandedDeltaRef.current = expandedPx - collapsedPx;
      setMeasuredHeights({ collapsedPx, expandedPx });
      // Late-loading images / font swaps reflow the twin after load; keep
      // the displayed frame in step rather than clipping the new content.
      try {
        const ObserverCtor =
          doc.defaultView?.ResizeObserver ??
          (typeof ResizeObserver !== 'undefined' ? ResizeObserver : null);
        const target = doc.body ?? doc.documentElement;
        if (ObserverCtor && target) {
          const observer = new ObserverCtor(() => applyMeasuredCollapsed(doc!));
          observer.observe(target);
          measureObserverRef.current = observer;
        }
      } catch {
        // Width-change effect and image listeners below still re-measure.
      }
      try {
        doc
          .querySelectorAll('img')
          .forEach((img) => img.addEventListener('load', () => applyMeasuredCollapsed(doc!)));
      } catch {
        // ResizeObserver-only coverage.
      }
    },
    [applyMeasuredCollapsed, readMeasuredHeightPx],
  );

  const effectiveHeights = resolveEffectiveMailFrameHeightsPx({
    estimate: heightEstimate,
    measuredCollapsedPx: measuredHeights?.collapsedPx ?? null,
    measuredExpandedPx: measuredHeights?.expandedPx ?? null,
  });

  // Render the email iframe at its full natural height (up to a 20,000px DoS
  // ceiling) so the outer thread pane is the ONLY vertical scrollbar — no
  // nested double-scrollbars inside the email body.
  const MAX_NATURAL_FRAME_PX = 20_000;
  const collapsedFrameHeightPx = effectiveHeights
    ? Math.min(MAX_NATURAL_FRAME_PX, Math.max(48, Math.round(effectiveHeights.collapsedPx)))
    : null;
  const frameHeightPx =
    effectiveHeights && collapsedFrameHeightPx !== null
      ? Math.min(
          MAX_NATURAL_FRAME_PX,
          Math.max(
            48,
            Math.round(frameExpanded ? effectiveHeights.expandedPx : effectiveHeights.collapsedPx),
          ),
        )
      : null;
  const hasQuotedText = preparedHtml !== null && preparedHtml.includes('quoted-toggle');
  const showExpandToggle =
    hasQuotedText &&
    effectiveHeights !== null &&
    collapsedFrameHeightPx !== null &&
    effectiveHeights.expandedPx > collapsedFrameHeightPx + 8;

  const handleFrameLoad = useCallback(() => {
    markThreadBodyPainted(threadId);
  }, [threadId]);

  // Thread hotkeys (e, s, Cmd+Z, ...) listen on the parent document,
  // but a click inside the body moves WKWebView's first responder
  // into the sandboxed frame, so plain keys never reach the app
  // (native3/native4). Blurring the frame on focus did not return
  // focus to the parent in WKWebView. Instead: watch pointer
  // down/up on the iframe element itself; a plain click (up within
  // a few px of down) cannot have selected text, so after the click
  // completes, move focus back to this container (tabIndex -1). A
  // drag likely selected text inside the frame — leave focus there
  // so Cmd+C and the native Copy menu keep working (the frame
  // selection itself is unreadable: opaque origin). Pure decision
  // logic lives in lib/mail-body-focus.ts.
  const frameRef = useRef<HTMLIFrameElement | null>(null);
  const frameDownRef = useRef<PointerPoint | null>(null);
  const framePointerDownRef = useRef(false);
  const focusRestoreTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const restoreParentFocus = useCallback(() => {
    try {
      // A parent-document selection means the user is working with
      // parent text; never steal focus from it.
      if (window.getSelection()?.toString()) return;
    } catch {
      // getSelection unavailable — fall through to the click decision.
    }
    try {
      const doc = frameRef.current?.contentDocument;
      const frameSelection =
        doc?.defaultView?.getSelection()?.toString() ?? doc?.getSelection()?.toString() ?? '';
      if (frameSelection) return;
    } catch {
      // Opaque origin: frame selection unreadable (expected, T2).
    }
    containerRef.current?.focus({ preventScroll: true });
  }, []);

  const clearFocusRestoreTimer = useCallback(() => {
    if (focusRestoreTimerRef.current !== null) {
      clearTimeout(focusRestoreTimerRef.current);
      focusRestoreTimerRef.current = null;
    }
  }, []);

  // Fallback for WebViews where pointer events do not reach the
  // iframe element: if focus entered the frame and no press is in
  // progress shortly after, treat it as a plain click. A press still
  // in progress at the deadline is left alone — its pointerup (when
  // the element receives it) makes the click-vs-drag decision.
  const scheduleFocusRestoreFallback = useCallback(() => {
    clearFocusRestoreTimer();
    focusRestoreTimerRef.current = setTimeout(() => {
      focusRestoreTimerRef.current = null;
      if (!framePointerDownRef.current) restoreParentFocus();
    }, 800);
  }, [clearFocusRestoreTimer, restoreParentFocus]);

  useEffect(() => {
    const frame = frameRef.current;
    if (!frame) return;
    const onPointerDown = (event: PointerEvent) => {
      frameDownRef.current = { x: event.clientX, y: event.clientY };
      framePointerDownRef.current = true;
    };
    const onPointerUp = (event: PointerEvent) => {
      const down = frameDownRef.current;
      framePointerDownRef.current = false;
      frameDownRef.current = null;
      clearFocusRestoreTimer();
      let parentSelectionText = '';
      try {
        parentSelectionText = window.getSelection()?.toString() ?? '';
      } catch {
        parentSelectionText = '';
      }
      if (shouldRestoreBodyFocus(down, { x: event.clientX, y: event.clientY }, parentSelectionText)) {
        // After the click completes, in the next frame, so the
        // frame's own click handling (links) already ran.
        requestAnimationFrame(() => restoreParentFocus());
      }
    };
    frame.addEventListener('pointerdown', onPointerDown);
    frame.addEventListener('pointerup', onPointerUp);
    return () => {
      frame.removeEventListener('pointerdown', onPointerDown);
      frame.removeEventListener('pointerup', onPointerUp);
      clearFocusRestoreTimer();
    };
  }, [displaySrcDoc, clearFocusRestoreTimer, restoreParentFocus]);

  return (
    <>
      {!loadImages && (processedData?.hasBlockedImages || cspViolation) && (
        <div className="mb-5 flex flex-wrap items-center gap-3">
          <button
            type="button"
            onClick={() => setTemporaryImagesEnabled(true)}
            className="bg-muted hover:bg-accent focus-visible:ring-ring inline-flex h-9 cursor-pointer items-center gap-2 rounded-full px-4 text-sm font-medium transition-colors outline-none focus-visible:ring-2 focus-visible:ring-inset"
          >
            <ImageIcon className="size-3.5 shrink-0" />
            {m['common.mail.showImages']()}
          </button>
          <button
            type="button"
            onClick={async () => {
              try {
                await trustSender();
              } catch (error) {
                console.error('Error trusting sender:', error);
              }
            }}
            className="text-muted-foreground hover:text-foreground focus-visible:ring-ring cursor-pointer rounded text-sm underline-offset-2 outline-none hover:underline focus-visible:ring-2 focus-visible:ring-inset"
          >
            {m['common.actions.trustSender']()}
          </button>
        </div>
      )}
      <div
        ref={containerRef}
        // Focus target for restoring parent keyboard focus after a
        // plain click inside the body frame (see restoreParentFocus).
        tabIndex={-1}
        className={cn(
          'mail-content no-scrollbar relative w-full flex-1 overflow-visible outline-none',
        )}
      >
        {displaySrcDoc && (
          <iframe
            ref={frameRef}
            id={frameId}
            title={m['common.app.emailContent']()}
            sandbox={MAIL_IFRAME_SANDBOX}
            scrolling="no"
            referrerPolicy="no-referrer"
            tabIndex={-1}
            srcDoc={displaySrcDoc}
            onLoad={handleFrameLoad}
            // Focus entered the frame (click into the body). Do NOT
            // blur here: that did not return focus in WKWebView and
            // would fight a selection drag. The pointerup handler
            // above restores parent focus after a plain click; this
            // is only the fallback timer for WebViews where pointer
            // events never reach the iframe element. Mail content
            // still cannot synthesize parent key events (no script
            // ever runs in the frame, T2).
            onFocus={scheduleFocusRestoreFallback}
            style={frameHeightPx !== null ? { height: frameHeightPx } : undefined}
            className={cn(
              'w-full border-0 bg-transparent',
              // Fallback only when no estimate is available (e.g. no
              // DOMParser): the previous bounded height.
              frameHeightPx === null && 'h-[min(640px,75dvh)]',
            )}
          />
        )}
        {srcDoc && (
          // Hidden measurement twin: same srcdoc/scriptless CSP as the
          // displayed frame, `allow-same-origin` only so the parent can
          // read its real WebView layout height. Invisible, inert, and
          // 1px tall (scrollHeight still reports the full content height).
          <iframe
            key={`measure-${id}-${theme}-${loadImages ? 'images' : 'no-images'}`}
            ref={measureFrameRef}
            aria-hidden="true"
            tabIndex={-1}
            title=""
            sandbox={MAIL_MEASURE_FRAME_SANDBOX}
            referrerPolicy="no-referrer"
            srcDoc={srcDoc}
            onLoad={handleMeasureFrameLoad}
            style={{
              width: containerWidthPx !== undefined ? containerWidthPx : '100%',
              height: 1,
            }}
            className="pointer-events-none invisible absolute top-0 left-0 border-0"
          />
        )}
        {showExpandToggle && (
          <div className="pb-2">
            <button
              type="button"
              aria-expanded={frameExpanded}
              aria-controls={frameId}
              onClick={() => setFrameExpanded((v) => !v)}
              className="bg-muted text-muted-foreground hover:bg-accent hover:text-foreground focus-visible:ring-ring inline-flex cursor-pointer items-center h-8 rounded-full px-3.5 text-sm font-medium transition-colors outline-none focus-visible:ring-2 focus-visible:ring-inset"
            >
              {frameExpanded ? m['common.app.hideQuoted']() : m['common.app.showQuoted']()}
            </button>
          </div>
        )}
      </div>
    </>
  );
}
