import type { LiveSessionMode } from "./languages";
import { normalizeLanguageId } from "./languages";

export type LiveConversationModelId =
  | "gemini-4-live"
  | "gemini-3.8-live"
  | "gemini-3.8-live-extended-thinking"
  | "gemini-3.1-flash-live-preview";

export type LiveThinkingLevel = "minimal" | "low" | "medium" | "high";

export interface LiveSessionPrefs {
  sessionMode: LiveSessionMode;
  targetLanguage: string;
  customInstruction: string;
  conversationModel: LiveConversationModelId;
  thinkingLevel: LiveThinkingLevel;
}

const STORAGE_KEY = "live-session-prefs";
// Bumped when the default conversation model changes, so saved prefs move to it once.
const PREFS_VERSION = 2;

const DEFAULTS: LiveSessionPrefs = {
  sessionMode: "translate",
  targetLanguage: "en",
  customInstruction: "",
  conversationModel: "gemini-4-live",
  thinkingLevel: "minimal",
};

function normalizeMode(mode: string | undefined): LiveSessionMode {
  if (mode === "conversation") return "conversation";
  if (mode === "bidirectional") return "bidirectional";
  return "translate";
}

function normalizeConversationModel(model: string | undefined): LiveConversationModelId {
  if (model === "gemini-3.8-live") return model;
  if (model === "gemini-3.8-live-extended-thinking") return model;
  if (model === "gemini-3.1-flash-live-preview") return model;
  return "gemini-4-live";
}

function normalizeThinkingLevel(level: string | undefined): LiveThinkingLevel {
  if (level === "low" || level === "medium" || level === "high") return level;
  return "minimal";
}

export function loadLivePrefs(): LiveSessionPrefs {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return { ...DEFAULTS };
    const parsed = JSON.parse(raw) as Partial<LiveSessionPrefs> & {
      sourceLanguage?: string;
      version?: number;
    };
    // Gemini 4 Live replaced both 3.8 Live models: move older saved prefs onto it,
    // keeping the thinking level only if Extended Thinking had been in use.
    if (parsed.version !== PREFS_VERSION) {
      const hadThinking = parsed.conversationModel === "gemini-3.8-live-extended-thinking";
      parsed.conversationModel = "gemini-4-live";
      if (!hadThinking) parsed.thinkingLevel = "minimal";
    }
    return {
      sessionMode: normalizeMode(parsed.sessionMode),
      targetLanguage: normalizeLanguageId(parsed.targetLanguage ?? DEFAULTS.targetLanguage),
      customInstruction: parsed.customInstruction ?? DEFAULTS.customInstruction,
      conversationModel: normalizeConversationModel(parsed.conversationModel),
      thinkingLevel: normalizeThinkingLevel(parsed.thinkingLevel),
    };
  } catch {
    return { ...DEFAULTS };
  }
}

export function saveLivePrefs(prefs: LiveSessionPrefs): void {
  localStorage.setItem(STORAGE_KEY, JSON.stringify({ ...prefs, version: PREFS_VERSION }));
}
