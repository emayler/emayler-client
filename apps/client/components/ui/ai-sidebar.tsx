import {
  fetchCurrentChatMessages,
  useChatConversations,
} from '@/components/ai-chat/use-conversations';
import { Tooltip, TooltipTrigger, TooltipContent } from '@/components/ui/tooltip';
import { useState, useEffect, useCallback, lazy, Suspense, type ComponentProps } from 'react';
import { AiSettingsDialog } from '@/components/ai-settings/ai-settings-dialog';
import type { AIChat as AIChatComponent } from '@/components/create/ai-chat';
import { ArrowsPointingIn, PanelLeftOpen, Phone } from '../icons/icons';
import { ChatHistoryButton } from '@/components/ai-chat/chat-history';
import { useAiDisabled, useAiEnabled } from '@/hooks/use-ai-enabled';
import { useActiveConnection } from '@/hooks/use-connections';
import { ResizablePanel } from '@/components/ui/resizable';
import { useSearchValue } from '@/hooks/use-search-value';
import { useQueryClient } from '@tanstack/react-query';
import { useTRPC } from '@/providers/query-provider';
import { Tools } from '@emayl/contract';
import { Button } from '@/components/ui/button';
import { useHotkeys } from 'react-hotkeys-hook';
import { useLabels } from '@/hooks/use-labels';

import { useAgentChat } from '@/lib/local-ai-agent';
import { X, Expand, Plus } from 'lucide-react';
import { useParams } from 'react-router';
import type { ChatMessage } from '@/components/ai-chat/chat-parts';

import { useAgent } from '@/lib/local-ai-agent';
import { useQueryState } from 'nuqs';
import { cn } from '@/lib/utils';
const posthog = { capture: (_event: string, _props?: Record<string, unknown>) => {} };
import { toast } from 'sonner';
import { m } from '@/paraglide/messages';
import { useAISidebar } from './ai-sidebar-hooks';

// UI-state hooks live in ai-sidebar-hooks.ts so lightweight shell surfaces
// don't pull this panel's chunk; re-exported for existing importers.
export { useAIFullScreen, useAISidebar } from './ai-sidebar-hooks';

// AIChat embeds the tiptap editor; only load it once the sidebar is opened.
const LazyAIChat = lazy(() =>
  import('@/components/create/ai-chat').then((mod) => ({ default: mod.AIChat })),
);
const AIChat = (props: ComponentProps<typeof AIChatComponent>) => (
  <Suspense fallback={null}>
    <LazyAIChat {...props} />
  </Suspense>
);

interface ChatHeaderProps {
  onClose: () => void;
  onToggleFullScreen: () => void;
  onToggleViewMode: () => void;
  isFullScreen: boolean;
  isPopup: boolean;
  onNewChat: () => void;
  history: React.ReactNode;
}

function ChatHeader({
  onClose,
  onToggleFullScreen,
  onToggleViewMode,
  isFullScreen,
  isPopup,
  onNewChat,
  history,
}: ChatHeaderProps) {
  return (
    <div className="relative flex items-center justify-between px-2.5 pt-[13px] pb-[10px]">
        <Tooltip>
          <TooltipTrigger asChild>
            <Button onClick={onClose} variant="ghost" className="md:h-fit md:px-2">
              <X className="dark:text-iconDark text-iconLight" />
              <span className="sr-only">Close chat</span>
            </Button>
          </TooltipTrigger>
          <TooltipContent>Close chat</TooltipContent>
        </Tooltip>

      <div className="flex items-center gap-2">
        {isFullScreen ? (
            <Tooltip>
              <TooltipTrigger asChild>
                <Button
                  onClick={onToggleFullScreen}
                  variant="ghost"
                  className="hidden md:flex md:h-fit md:px-2"
                >
                  <ArrowsPointingIn className="dark:fill-iconDark fill-iconLight" />
                  <span className="sr-only">Toggle view mode</span>
                </Button>
              </TooltipTrigger>
              <TooltipContent>Remove full screen</TooltipContent>
            </Tooltip>
        ) : (
          <>
              <Tooltip>
                <TooltipTrigger asChild>
                  <Button
                    onClick={onToggleFullScreen}
                    variant="ghost"
                    className="hidden md:flex md:h-fit md:px-2"
                  >
                    <Expand className="dark:text-iconDark text-iconLight" />
                    <span className="sr-only">Toggle view mode</span>
                  </Button>
                </TooltipTrigger>
                <TooltipContent>Go to full screen</TooltipContent>
              </Tooltip>

              <Tooltip>
                <TooltipTrigger asChild>
                  <Button
                    onClick={onToggleViewMode}
                    variant="ghost"
                    className="hidden md:flex md:h-fit md:px-2"
                  >
                    {isPopup ? (
                      <PanelLeftOpen className="dark:fill-iconDark fill-iconLight" />
                    ) : (
                      <Phone className="dark:fill-iconDark fill-iconLight" />
                    )}
                    <span className="sr-only"></span>
                  </Button>
                </TooltipTrigger>
                <TooltipContent>Go to {isPopup ? 'sidebar' : 'popup'}</TooltipContent>
              </Tooltip>
          </>
        )}

        <AiSettingsDialog />

        {history}

          <Tooltip>
            <TooltipTrigger asChild>
              <Button onClick={onNewChat} variant="ghost" className="md:h-fit md:px-2">
                <Plus className="dark:text-iconDark text-iconLight" />
                <span className="sr-only">New chat</span>
              </Button>
            </TooltipTrigger>
            <TooltipContent>New chat</TooltipContent>
          </Tooltip>
      </div>
    </div>
  );
}

interface AISidebarProps {
  className?: string;
}


/** Persisted chat UI state: query params plus their localStorage mirrors. */
const AI_CHAT_STORAGE_KEYS = ['ai-sidebar-open', 'ai-viewmode', 'ai-fullscreen'];

/**
 * Clears persisted chat state (open sidebar/popup, view mode, fullscreen) once
 * AI is turned off, so a stale `?aiSidebar=true` or saved fullscreen can't
 * reopen chat or hide the app sidebar, and chat starts closed if re-enabled.
 */
function useClearAiChatStateWhenDisabled() {
  const aiDisabled = useAiDisabled();
  const [open, setOpenQuery] = useQueryState('aiSidebar');
  const [viewMode, setViewModeQuery] = useQueryState('viewMode');
  const [fullScreen, setIsFullScreenQuery] = useQueryState('isFullScreen');

  useEffect(() => {
    if (!aiDisabled) return;
    if (typeof window !== 'undefined')
      AI_CHAT_STORAGE_KEYS.forEach((key) => localStorage.removeItem(key));
    if (open !== null) setOpenQuery(null).catch(console.error);
    if (viewMode !== null) setViewModeQuery(null).catch(console.error);
    if (fullScreen !== null) setIsFullScreenQuery(null).catch(console.error);
  }, [
    aiDisabled,
    open,
    viewMode,
    fullScreen,
    setOpenQuery,
    setViewModeQuery,
    setIsFullScreenQuery,
  ]);
}

/**
 * The AI chat sidebar/popup. Renders nothing (and opens no chat socket or
 * Meta+0 hotkey) when the user has turned AI off.
 */
function AISidebar(props: AISidebarProps) {
  const aiEnabled = useAiEnabled();
  useClearAiChatStateWhenDisabled();
  // The panel suspends while the open chat's saved messages load.
  return aiEnabled ? (
    <Suspense fallback={null}>
      <AISidebarPanel {...props} />
    </Suspense>
  ) : null;
}

function AISidebarPanel({ className }: AISidebarProps) {
  const { open, setOpen, isFullScreen, setIsFullScreen, toggleViewMode, isSidebar, isPopup } =
    useAISidebar();
  const queryClient = useQueryClient();
  const trpc = useTRPC();
  const [threadId] = useQueryState('threadId');
  const { folder } = useParams<{ folder: string }>();
  const { refetch: refetchLabels } = useLabels();
  const [searchValue] = useSearchValue();
  const { data: activeConnection } = useActiveConnection();

  const agent = useAgent({
    agent: 'EmaylAgent',
    name: activeConnection?.id ? String(activeConnection.id) : 'general',
    host: `${import.meta.env.VITE_PUBLIC_BACKEND_URL}`,
    onError: (e) => console.error(e),
  });

  const connectionId = activeConnection?.id ? String(activeConnection.id) : undefined;
  const { startNew } = useChatConversations(connectionId, false);
  // Bumped when switching chats so the composer, queue and attachments reset.
  const [chatKey, setChatKey] = useState(0);

  const chatState = useAgentChat({
    getInitialMessages: ({ name }) =>
      fetchCurrentChatMessages(name === 'general' ? undefined : name) as Promise<ChatMessage[]>,
    agent,
    maxSteps: 10,
    // Batch streamed updates; one render per chunk can exceed React's update depth.
    experimental_throttle: 50,
    body: {
      threadId: threadId ?? undefined,
      currentFolder: folder ?? undefined,
      currentFilter: searchValue.value ?? undefined,
    },
    onError(error) {
      console.error('Error in useChat', error);
      posthog.capture('AI Chat Error', {
        error: error.message,
        threadId: threadId ?? undefined,
        currentFolder: folder ?? undefined,
        currentFilter: searchValue.value ?? undefined,
        messages: chatState.messages,
      });
      toast.error(m['common.toasts.errorTryAgain']());
    },
    onResponse: (response) => {
      posthog.capture('AI Chat Response', {
        response,
        threadId: threadId ?? undefined,
        currentFolder: folder ?? undefined,
        currentFilter: searchValue.value ?? undefined,
        messages: chatState.messages,
      });
      if (!response.ok) {
        throw new Error('Failed to send message');
      }
    },
    async onFinish() {
      // Cloud tools execute server-side, so there may be no client tool event.
      await queryClient.invalidateQueries({ queryKey: trpc.mail.pathKey() });
      await refetchLabels();
    },
    async onToolCall({ toolCall }) {
      posthog.capture('AI Chat Tool Call', {
        toolCall,
        threadId: threadId ?? undefined,
        currentFolder: folder ?? undefined,
        currentFilter: searchValue.value ?? undefined,
        messages: chatState.messages,
      });
      switch (toolCall.toolName) {
        case Tools.CreateLabel:
        case Tools.DeleteLabel:
          await refetchLabels();
          break;
        case Tools.SendEmail:
          await queryClient.invalidateQueries({
            queryKey: trpc.mail.listThreads.queryKey({ folder: 'sent' }),
          });
          break;
        case Tools.MarkThreadsRead:
        case Tools.MarkThreadsUnread:
        case Tools.ModifyLabels:
        case Tools.BulkDelete:
          await refetchLabels();
          await Promise.all(
            (toolCall.args as { threadIds: string[] }).threadIds.map((id) =>
              queryClient.invalidateQueries({
                queryKey: trpc.mail.get.queryKey({ id }),
              }),
            ),
          );
          break;
      }
    },
  });

  useHotkeys('Meta+0', () => {
    setOpen(!open);
  });

  // Archives the open chat on the server; it stays in history.
  const handleNewChat = useCallback(() => {
    chatState.stop();
    setChatKey((k) => k + 1);
    if (connectionId) startNew.mutate();
    else chatState.setMessages([]);
  }, [chatState, connectionId, startNew]);

  const history = (
    <ChatHistoryButton
      connectionId={connectionId}
      onOpen={() => {
        chatState.stop();
        setChatKey((k) => k + 1);
      }}
    />
  );

  return (
    <>
      {open && (
        <>
          {/* Desktop view - visible on md and larger screens */}
          {isSidebar && !isFullScreen && (
            <>
              <div className="w-px opacity-0" />
              <ResizablePanel
                defaultSize={24}
                minSize={24}
                maxSize={24}
                className="bg-panelLight dark:bg-panelDark mr-1 mb-1 hidden h-[calc(100dvh-8px)] shadow-sm md:block md:rounded-2xl md:shadow-sm"
              >
                <div className={cn('h-[calc(98vh)]', 'flex flex-col', '', className)}>
                  <div className="flex h-full flex-col">
                    <ChatHeader
                      onClose={() => {
                        setOpen(false);
                        setIsFullScreen(false);
                      }}
                      onToggleFullScreen={() => setIsFullScreen(!isFullScreen)}
                      onToggleViewMode={toggleViewMode}
                      isFullScreen={isFullScreen}
                      isPopup={isPopup}
                                            onNewChat={handleNewChat}
                      history={history}
                    />
                    <div className="relative flex-1 overflow-hidden">
                      <AIChat key={chatKey} {...chatState} />
                    </div>
                  </div>
                </div>
              </ResizablePanel>
            </>
          )}

          {/* Popup view - visible on small screens or when popup mode is selected */}
          <div
            tabIndex={0}
            className={cn(
              'fixed inset-0 z-overlay flex items-center justify-center bg-transparent p-4 backdrop-blur-sm transition-opacity duration-(--motion-duration-fast) ease-emayl sm:inset-auto sm:right-4 sm:bottom-4 sm:flex-col sm:items-end sm:justify-end sm:p-0 lg:opacity-40 lg:hover:opacity-100',
              'md:hidden',
              isPopup && !isFullScreen && 'md:flex',
              isFullScreen && 'inset-0! flex! p-0! opacity-100! backdrop-blur-none!',
              'rounded-2xl focus:opacity-100',
            )}
          >
            <div
              className={cn(
                'bg-panelLight dark:bg-panelDark w-full overflow-hidden rounded-2xl border border-hairline shadow-lg',
                'md:hidden',
                isPopup && !isFullScreen && 'w-[600px] max-w-[90vw] sm:w-[400px] md:block',
                isFullScreen && 'block! max-w-none! rounded-none! border-none!',
              )}
            >
              <div
                className={cn(
                  'flex w-full flex-col',
                  isFullScreen ? 'h-screen' : 'h-[90vh] sm:h-[600px] sm:max-h-[85vh]',
                )}
              >
                {/* Fullscreen drag strip: the app sidebar (and its strip)
                    unmounts in AI fullscreen, leaving the borderless
                    window draggable only via this in-flow zone above the
                    header — no overlap with ChatHeader's buttons. */}
                {isFullScreen && (
                  <div data-tauri-drag-region="" aria-hidden="true" className="h-[52px] shrink-0" />
                )}
                <ChatHeader
                  onClose={() => {
                    setOpen(false);
                    setIsFullScreen(false);
                  }}
                  onToggleFullScreen={() => setIsFullScreen(!isFullScreen)}
                  onToggleViewMode={toggleViewMode}
                  isFullScreen={isFullScreen}
                  isPopup={isPopup}
                                    onNewChat={handleNewChat}
                  history={history}
                />
                <div className="relative flex-1 overflow-hidden">
                  <AIChat key={chatKey} {...chatState} />
                </div>
              </div>
            </div>
          </div>
        </>
      )}
    </>
  );
}

export default AISidebar;
