// Local stand-in for the Cloudflare `agents/react` + `agents/ai-react`
// transport used by the AI sidebar. AI is disabled in the local client:
// these hooks return an empty, ready chat state and never open a socket.
import type { Message } from 'ai';

export interface LocalAgent {
  name?: string;
}

export function useAgent(options?: {
  agent?: string;
  name?: string;
  host?: string;
  onError?: (error: unknown) => void;
}): LocalAgent {
  void options;
  return { name: options?.name ?? 'general' };
}

export type LocalAgentChatStatus = 'ready' | 'submitted' | 'streaming' | 'error';

export interface LocalAgentChat {
  messages: Message[];
  append: (
    message: { role: string; content: string },
    options?: unknown,
  ) => Promise<string | undefined>;
  error: Error | undefined;
  status: LocalAgentChatStatus;
  stop: () => void;
  reload: () => Promise<string | undefined>;
  setMessages: (messages: Message[]) => void;
}

export interface LocalAgentChatOptions {
  agent?: unknown;
  getInitialMessages?: (args: { name: string }) => Promise<Message[]>;
  maxSteps?: number;
  experimental_throttle?: number;
  body?: Record<string, unknown>;
  onError?: (error: Error) => void;
  onResponse?: (response: Response) => void;
  onFinish?: () => void | Promise<void>;
  onToolCall?: (args: {
    toolCall: { toolName: string; args: unknown };
  }) => void | Promise<void>;
}

export function useAgentChat(_options?: LocalAgentChatOptions): LocalAgentChat {
  return {
    messages: [],
    append: async () => undefined,
    error: undefined,
    status: 'ready',
    stop: () => {},
    reload: async () => undefined,
    setMessages: () => {},
  };
}