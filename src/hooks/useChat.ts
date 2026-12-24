import { useState, useCallback, useRef, useEffect, useMemo } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Message, EndpointType, ModelConfig, ChatSession, TokenUsage } from "../types";

const STORAGE_KEY = "chat-sessions";
const ACTIVE_SESSION_KEY = "chat-active-session";

function createDefaultSession(): ChatSession {
  return {
    id: `session-${Date.now()}`,
    name: "Prompt 1",
    messages: [],
    createdAt: Date.now(),
  };
}

function loadChatSessions(): ChatSession[] {
  try {
    const saved = localStorage.getItem(STORAGE_KEY);
    if (saved) {
      const parsed = JSON.parse(saved) as ChatSession[];
      if (Array.isArray(parsed) && parsed.length > 0) {
        return parsed;
      }
    }
  } catch (e) {
    console.error("Failed to load chat sessions:", e);
  }
  return [createDefaultSession()];
}

function loadActiveSessionId(sessions: ChatSession[]): string {
  try {
    const saved = localStorage.getItem(ACTIVE_SESSION_KEY);
    if (saved && sessions.some((s) => s.id === saved)) {
      return saved;
    }
  } catch (e) {
    console.error("Failed to load active chat session:", e);
  }
  return sessions[0]?.id ?? "";
}

interface ChatOptions {
  model: ModelConfig;
  endpoint: EndpointType;
  apiKey: string;
  projectId: string;
  use1MContext?: boolean;
  useMemory?: boolean;
  useGrounding?: boolean;
  thinkingLevel?: string;
  includeThoughts?: boolean;
  customUrl?: string;
  customLogin?: string;
  customPassword?: string;
}

interface GenerateImageOptions {
  prompt: string;
  apiKey: string;
  editImage?: string;
  editImageMimeType?: string;
  modelId?: string;
  searchMode?: string;
  imageSize?: string;
}

interface ChatResponse {
  content: string;
  rawJson: string;
  inputTokens: number;
  outputTokens: number;
}

let initialChatState: { sessions: ChatSession[]; activeSessionId: string } | undefined;

function getInitialChatState(): { sessions: ChatSession[]; activeSessionId: string } {
  if (!initialChatState) {
    const sessions = loadChatSessions();
    initialChatState = { sessions, activeSessionId: loadActiveSessionId(sessions) };
  }
  return initialChatState;
}

export function useChat() {
  const [sessions, setSessions] = useState<ChatSession[]>(
    () => getInitialChatState().sessions
  );
  const [activeSessionId, setActiveSessionId] = useState<string>(
    () => getInitialChatState().activeSessionId
  );
  const [isLoading, setIsLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // Each image is kept with the prompt that made it, so deleting one cannot shift the other.
  const [generated, setGenerated] = useState<{ image: string; prompt: string }[]>([]);
  const generatedImages = useMemo(() => generated.map((g) => g.image), [generated]);
  const imagePrompts = useMemo(() => generated.map((g) => g.prompt), [generated]);
  const [isImageLoading, setIsImageLoading] = useState(false);
  const [imageError, setImageError] = useState<string | null>(null);
  const [lastTokenUsage, setLastTokenUsage] = useState<TokenUsage | null>(null);
  const [lastRawJson, setLastRawJson] = useState<string | null>(null);
  const [totalTokens, setTotalTokens] = useState<{ input: number; output: number; cost: number }>({ input: 0, output: 0, cost: 0 });
  // Only the newest request of each kind may update state: a stopped or superseded
  // one must not append its reply or clear the spinner of the request that replaced it.
  const chatRequestRef = useRef(0);
  const imageRequestRef = useRef(0);

  useEffect(() => {
    try {
      localStorage.setItem(STORAGE_KEY, JSON.stringify(sessions));
    } catch (e) {
      // Over the storage quota: keep the session usable in memory instead of crashing.
      console.error("Failed to save chat sessions:", e);
    }
  }, [sessions]);

  useEffect(() => {
    if (activeSessionId) {
      localStorage.setItem(ACTIVE_SESSION_KEY, activeSessionId);
    }
  }, [activeSessionId]);

  const activeSession = sessions.find(s => s.id === activeSessionId) || sessions[0];
  const messages = activeSession?.messages || [];

  const sendMessage = useCallback(async (
    prompt: string,
    options: ChatOptions,
    attachedFile?: { path: string; data: string; mimeType: string }
  ) => {
    const requestId = ++chatRequestRef.current;
    setIsLoading(true);
    setError(null);

    const userMessage: Message = { role: "user", content: prompt };

    setSessions(prev => prev.map(s =>
      s.id === activeSessionId
        ? { ...s, messages: [...s.messages, userMessage] }
        : s
    ));

    try {
      const response = await invoke<ChatResponse>("send_chat_message", {
        prompt,
        history: messages,
        modelId: options.model.modelId,
        aiStudioModelId: options.model.aiStudioModelId,
        publisher: options.model.publisher,
        endpoint: options.endpoint,
        apiKey: options.apiKey,
        projectId: options.projectId,
        use1mContext: options.use1MContext || false,
        useMemory: options.useMemory || false,
        useGrounding: options.useGrounding || false,
        thinkingLevel: options.thinkingLevel,
        includeThoughts: options.includeThoughts ?? true,
        customUrl: options.customUrl,
        customLogin: options.customLogin,
        customPassword: options.customPassword,
        attachedFile,
      });

      // Stopped or superseded: don't update with the response
      if (requestId !== chatRequestRef.current) {
        return;
      }

      const assistantMessage: Message = { role: "assistant", content: response.content };

      setSessions(prev => prev.map(s =>
        s.id === activeSessionId
          ? { ...s, messages: [...s.messages, assistantMessage] }
          : s
      ));

      // Price the reply now, with the model that produced it (models.ts prices are per
      // 1K tokens), so switching models later does not reprice earlier replies.
      const cost =
        (response.inputTokens * options.model.pricing.input +
          response.outputTokens * options.model.pricing.output) / 1_000;
      setLastTokenUsage({ inputTokens: response.inputTokens, outputTokens: response.outputTokens, cost });
      setLastRawJson(response.rawJson);
      setTotalTokens(prev => ({
        input: prev.input + response.inputTokens,
        output: prev.output + response.outputTokens,
        cost: prev.cost + cost,
      }));

      return response.content;
    } catch (e) {
      console.error("sendMessage ERROR:", e);
      if (requestId === chatRequestRef.current) {
        const errorMsg = e instanceof Error ? e.message : String(e);
        setError(errorMsg);
      }
    } finally {
      if (requestId === chatRequestRef.current) {
        setIsLoading(false);
      }
    }
  }, [messages, activeSessionId]);

  const generateImage = useCallback(async (options: GenerateImageOptions) => {
    const requestId = ++imageRequestRef.current;
    setIsImageLoading(true);
    setImageError(null);

    try {
      const imageBase64 = await invoke<string>("generate_image", {
        prompt: options.prompt,
        apiKey: options.apiKey,
        editImage: options.editImage,
        editImageMimeType: options.editImageMimeType,
        modelId: options.modelId,
        searchMode: options.searchMode,
        imageSize: options.imageSize,
      });

      if (requestId !== imageRequestRef.current) {
        return;
      }

      setGenerated(prev => [...prev, { image: imageBase64, prompt: options.prompt }]);
      return imageBase64;
    } catch (e) {
      if (requestId === imageRequestRef.current) {
        const errorMsg = e instanceof Error ? e.message : String(e);
        setImageError(errorMsg);
      }
    } finally {
      if (requestId === imageRequestRef.current) {
        setIsImageLoading(false);
      }
    }
  }, []);

  const saveImage = useCallback(async (imageBase64: string, filename: string) => {
    try {
      await invoke("save_image", { imageBase64, filename });
    } catch (e) {
      const errorMsg = e instanceof Error ? e.message : String(e);
      setError(errorMsg);
      throw e;
    }
  }, []);

  const clearMessages = useCallback(() => {
    setSessions(prev => prev.map(s =>
      s.id === activeSessionId
        ? { ...s, messages: [] }
        : s
    ));
    setError(null);
    setLastTokenUsage(null);
    setLastRawJson(null);
  }, [activeSessionId]);

  const clearImages = useCallback(() => {
    setGenerated([]);
    setImageError(null);
  }, []);

  const createSession = useCallback(() => {
    const newId = String(Date.now());
    const newSession: ChatSession = {
      id: newId,
      name: `Prompt ${sessions.length + 1}`,
      messages: [],
      createdAt: Date.now(),
    };
    setSessions(prev => [...prev, newSession]);
    setActiveSessionId(newId);
    setLastTokenUsage(null);
    setLastRawJson(null);
  }, [sessions.length]);

  const deleteSession = useCallback((id: string) => {
    if (sessions.length <= 1) return;

    setSessions(prev => prev.filter(s => s.id !== id));
    if (activeSessionId === id) {
      const remaining = sessions.filter(s => s.id !== id);
      setActiveSessionId(remaining[0]?.id || "1");
    }
  }, [sessions, activeSessionId]);

  const renameSession = useCallback((id: string, name: string) => {
    setSessions(prev => prev.map(s =>
      s.id === id ? { ...s, name } : s
    ));
  }, []);

  const stopGeneration = useCallback(() => {
    chatRequestRef.current++;
    setIsLoading(false);
    setError("Generation stopped by user");
  }, []);

  const deleteImage = useCallback((index: number) => {
    setGenerated(prev => prev.filter((_, i) => i !== index));
  }, []);

  return {
    messages,
    sessions,
    activeSessionId,
    setActiveSessionId,
    isLoading,
    error,
    generatedImages,
    imagePrompts,
    isImageLoading,
    imageError,
    lastTokenUsage,
    lastRawJson,
    totalTokens,
    sendMessage,
    generateImage,
    saveImage,
    clearMessages,
    clearImages,
    deleteImage,
    createSession,
    deleteSession,
    renameSession,
    stopGeneration,
    setError,
  };
}
