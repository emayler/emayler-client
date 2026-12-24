// @ts-expect-error react-dom provides ESM browser build without TS typings yet
import { renderToReadableStream } from 'react-dom/server.browser';
import type { AppLoadContext, EntryContext } from 'react-router';
import { ServerRouter } from 'react-router';
import { isbot } from 'isbot';
import { ANIMATIONS_INIT_SCRIPT } from '../lib/motion-preference';

export default async function handleRequest(
  request: Request,
  responseStatusCode: number,
  responseHeaders: Headers,
  routerContext: EntryContext,
  _loadContext: AppLoadContext,
) {
  let shellRendered = false;
  const userAgent = request.headers.get('user-agent');

  const body = await renderToReadableStream(
    <ServerRouter context={routerContext} url={request.url} />,
    {
      onError(error: unknown) {
        responseStatusCode = 500;
        // Log streaming rendering errors from inside the shell.  Don't log
        // errors encountered during initial shell rendering since they'll
        // reject and get logged in handleDocumentRequest.
        if (shellRendered) {
          console.error(error);
        }
      },
    },
  );
  shellRendered = true;

  // Ensure requests from bots and SPA Mode renders wait for all content to load before responding
  // https://react.dev/reference/react-dom/server/renderToPipeableStream#waiting-for-all-content-to-load-for-crawlers-and-static-generation
  if ((userAgent && isbot(userAgent)) || routerContext.isSpaMode) {
    await body.allReady;
  }

  responseHeaders.set('Content-Type', 'text/html');
  return new Response(injectAnimationsScript(body), {
    headers: responseHeaders,
    status: responseStatusCode,
  });
}

/**
 * Inline the boot script into the server-rendered <head> after React has
 * finished rendering the shell, so React 19 never renders a <script> element
 * on the client (it warns and refuses to execute them) while it still runs
 * synchronously before first paint.
 */
function injectAnimationsScript(body: ReadableStream<Uint8Array>): ReadableStream<Uint8Array> {
  const tag = `<script>${ANIMATIONS_INIT_SCRIPT}</script>`;
  const decoder = new TextDecoder();
  const encoder = new TextEncoder();
  let buffer = '';
  let injected = false;
  return body.pipeThrough(
    new TransformStream<Uint8Array, Uint8Array>({
      transform(chunk, controller) {
        if (injected) {
          controller.enqueue(chunk);
          return;
        }
        buffer += decoder.decode(chunk, { stream: true });
        const headEnd = buffer.indexOf('</head>');
        if (headEnd !== -1) {
          const output = buffer.slice(0, headEnd) + tag + buffer.slice(headEnd);
          buffer = '';
          injected = true;
          controller.enqueue(encoder.encode(output));
        }
      },
      flush(controller) {
        buffer += decoder.decode();
        if (!injected && buffer) controller.enqueue(encoder.encode(buffer));
      },
    }),
  );
}
