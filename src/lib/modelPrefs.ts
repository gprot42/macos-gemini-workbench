import { MODELS } from "../models";
import { EndpointType } from "../types";

const DEFAULT_MODEL_ID = "claude-opus-5-5";
const DEFAULT_ENDPOINT: EndpointType = "vertex_ai";
const AI_STUDIO_FALLBACK_MODEL_ID = "gemini-helium";

/** Retired model IDs mapped onto current replacements. */
const MODEL_ID_ALIASES: Record<string, string> = {
  "grok-4-1": "grok-4-6",
  "grok-4": "grok-4-6",
  "grok-3": "grok-4-6",
  "grok-3-fast": "grok-4-6",
  "grok-3-mini": "grok-4-6",
  "openrouter-gemini-3-pro": "openrouter-gemini-3-1-pro",
  "openrouter-gemini-3-deep-think": "openrouter-gemini-3-1-pro",
  "kilocode-gemini-3-pro": "kilocode-gemini-3-1-pro",
  "kilocode-gemini-3-deep-think": "kilocode-gemini-3-1-pro",
  "openrouter-llama-405b": "openrouter-llama-4-maverick",
  "openrouter-deepseek-r1": "openrouter-deepseek-v4-pro",
};

export function resolveModelId(modelId: string | undefined): string {
  if (modelId && MODELS[modelId]) {
    return modelId;
  }
  if (modelId) {
    const aliased = MODEL_ID_ALIASES[modelId];
    if (aliased && MODELS[aliased]) {
      return aliased;
    }
  }
  return DEFAULT_MODEL_ID;
}

/** Model to use on AI Studio when Vertex AI is unavailable (no service account). */
export function resolveAiStudioModelId(modelId: string): string {
  if (MODELS[modelId]?.endpointSupport.includes("ai_studio")) {
    return modelId;
  }
  return AI_STUDIO_FALLBACK_MODEL_ID;
}

/** Models that can be used in the chat tab (not image-only or Deep Research entries). */
export function isChatModel(model: { id: string; supportsImageGeneration?: boolean }): boolean {
  return !model.supportsImageGeneration && model.id !== "gemini-deep-research";
}

/** Thinking levels the model accepts, in menu order. */
export function thinkingLevelsFor(modelId: string): string[] {
  // Gemini 3.7 Flash and Gemini 4 only accept low/medium/high thinking levels.
  const noMinimal = ["gemini-3-7-flash", "gemini-3.7-flash", "gemini-4-"].some((m) => modelId.includes(m));
  const xhigh = [
    "grok-4-6", "grok-4.6", "grok-4-7", "grok-4.7",
    "claude-opus-5-5", "claude-sonnet-5-5", "claude-haiku-5-5", "claude-fable-5-2",
    "gemini-4-neon", "gemini-4-hydrogen", "gemini-helium",
  ].some((m) => modelId.includes(m));
  return ["none", ...(noMinimal ? [] : ["minimal"]), "low", "medium", "high", ...(xhigh ? ["xhigh"] : [])];
}

export function resolveEndpoint(
  endpoint: string | undefined,
  modelId: string
): EndpointType {
  const model = MODELS[modelId];
  const candidate = endpoint as EndpointType;
  // Custom has no model list of its own; it works with whatever model name is typed.
  if (candidate === "custom" || model?.endpointSupport.includes(candidate)) {
    return candidate;
  }
  return model?.endpointSupport[0] ?? DEFAULT_ENDPOINT;
}