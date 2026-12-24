import { useState, useEffect } from "react";
import {
  Header,
  ModelSelector,
  ChatPanel,
  ImageGenerator,
  SettingsPanel,
  ProjectsPanel,
  DeepResearchPanel,
  ResearchSessionTabs,
  LayoutParserPanel,
  CodingAgentPanel,
  VeoPanel,
} from "./components";
import { GeminiLivePanel } from "./components/GeminiLivePanel";
import { GeminiTTSPanel } from "./components/GeminiTTSPanel";
import { SpeechToTextPanel } from "./components/SpeechToTextPanel";
import { KnowledgeBasePanel } from "./components/KnowledgeBasePanel";
import { useSettings, useChat } from "./hooks";
import { useResearchSessions } from "./hooks/useResearchSessions";
import { MODELS } from "./models";
import { isChatModel, resolveAiStudioModelId, resolveEndpoint, resolveModelId, thinkingLevelsFor } from "./lib/modelPrefs";
import { invoke } from "@tauri-apps/api/core";
import { ask } from "@tauri-apps/plugin-dialog";
import { EndpointType, ChatSession } from "./types";
import { ExternalLink } from "lucide-react";

const DocLink = ({ url, label }: { url: string; label?: string }) => (
  <a
    href={url}
    target="_blank"
    rel="noopener noreferrer"
    className="inline-flex items-center gap-1 text-xs theme-text-muted hover:text-blue-500 transition-colors"
  >
    <ExternalLink className="h-3 w-3" />
    {label || "Docs"}
  </a>
);

// Model offered for "Redraw with …" on each generated image.
const IMAGE_REDRAW_MODEL: Record<string, string> = {
  "nano-banana-pro": "nano-banana-2-1",
  "nano-banana-3": "nano-banana-2-1",
  "nano-banana-2-1": "nano-banana-2",
  "nano-banana-2": "nano-banana-2-lite",
  "nano-banana-2-lite": "nano-banana-2-1",
};

function App() {
  const { settings, updateSettings, saveApiKey, loading } = useSettings();
  const {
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
    clearMessages,
    createSession,
    deleteSession,
    renameSession,
    stopGeneration,
    deleteImage,
    clearImages: _clearImages,
  } = useChat();

  const researchSessions = useResearchSessions();

  const [activeTab, setActiveTab] = useState<"chat" | "image" | "research" | "parser" | "code" | "video" | "rag" | "live" | "stt" | "tts">("chat");
  const [showSettings, setShowSettings] = useState(false);
  const [showProjects, setShowProjects] = useState(false);
  const [showAbout, setShowAbout] = useState(false);
  const [selectedModel, setSelectedModel] = useState("claude-opus-5-5");
  const [selectedImageModel, setSelectedImageModel] = useState<"nano-banana-pro" | "nano-banana-3" | "nano-banana-2-1" | "nano-banana-2" | "nano-banana-2-lite">("nano-banana-pro");
  const [selectedEndpoint, setSelectedEndpoint] = useState<EndpointType>("vertex_ai");
  const [use1MContext, setUse1MContext] = useState(false);
  const [useMemory, setUseMemory] = useState(false);
  const [useGrounding, setUseGrounding] = useState(false);
  const [thinkingLevel, setThinkingLevel] = useState("high");
  const [activeProject, setActiveProject] = useState<string | null>(null);
  const [customUrl, setCustomUrl] = useState(() => localStorage.getItem("custom-endpoint-url") ?? "");
  const [customModel, setCustomModel] = useState(() => localStorage.getItem("custom-endpoint-model") ?? "");

  useEffect(() => {
    try {
      localStorage.setItem("custom-endpoint-url", customUrl);
      localStorage.setItem("custom-endpoint-model", customModel);
    } catch {
      // Not worth interrupting the session over; the fields just won't be remembered.
    }
  }, [customUrl, customModel]);

  useEffect(() => {
    const model = MODELS[selectedModel];
    if (model && !model.endpointSupport.includes(selectedEndpoint)) {
      const firstAvailable = Object.values(MODELS).find((m) =>
        m.endpointSupport.includes(selectedEndpoint)
      );
      if (firstAvailable) {
        setSelectedModel(firstAvailable.id);
      }
    }
  }, [selectedEndpoint, selectedModel]);

  useEffect(() => {
    const model = MODELS[selectedModel];
    if (model?.defaultGrounding) {
      setUseGrounding(true);
    }
  }, [selectedModel]);

  // Apply custom colors as CSS variables
  useEffect(() => {
    const root = document.documentElement;
    if (settings.customColors?.accentColor) {
      root.style.setProperty('--accent', settings.customColors.accentColor);
    } else {
      root.style.removeProperty('--accent');
    }
    if (settings.customColors?.userMessageBg) {
      root.style.setProperty('--user-message-bg', settings.customColors.userMessageBg);
    } else {
      root.style.removeProperty('--user-message-bg');
    }
    if (settings.customColors?.assistantMessageBg) {
      root.style.setProperty('--assistant-message-bg', settings.customColors.assistantMessageBg);
    } else {
      root.style.removeProperty('--assistant-message-bg');
    }
  }, [settings.customColors]);

  useEffect(() => {
    if (settings.activeProject) {
      setActiveProject(settings.activeProject);
    }
  }, [settings.activeProject]);

  useEffect(() => {
    if (loading) return;
    const modelId = resolveModelId(settings.selectedModel);
    const endpoint = resolveEndpoint(settings.selectedEndpoint, modelId);
    setSelectedModel(modelId);
    setSelectedEndpoint(endpoint);

    // Vertex AI can't use an API key; with only an AI Studio key, start on AI Studio instead.
    if (endpoint !== "vertex_ai" || !settings.aiStudioKey) return;
    let cancelled = false;
    invoke<boolean>("has_service_account")
      .then((hasServiceAccount) => {
        if (cancelled || hasServiceAccount) return;
        setSelectedModel(resolveAiStudioModelId(modelId));
        setSelectedEndpoint("ai_studio");
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [loading, settings.selectedModel, settings.selectedEndpoint, settings.aiStudioKey]);

  useEffect(() => {
    const handleKeyDown = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key === "t") {
        e.preventDefault();
        createSession();
      }
      if ((e.ctrlKey || e.metaKey) && e.key === "w") {
        e.preventDefault();
        // Only close a prompt tab while looking at it, and never silently drop a conversation.
        if (activeTab !== "chat" || sessions.length <= 1) return;
        const session = sessions.find((s) => s.id === activeSessionId);
        if (!session?.messages.length) {
          deleteSession(activeSessionId);
          return;
        }
        ask(`Close "${session.name}" and delete its ${session.messages.length} message(s)?`, {
          title: "Close prompt",
          kind: "warning",
        })
          .then((confirmed) => {
            if (confirmed) deleteSession(activeSessionId);
          })
          .catch(() => {});
      }
    };

    document.addEventListener("keydown", handleKeyDown);
    return () => document.removeEventListener("keydown", handleKeyDown);
  }, [createSession, deleteSession, activeSessionId, sessions, activeTab]);

  const getApiKeyForEndpoint = (endpoint: EndpointType): string => {
    switch (endpoint) {
      case "ai_studio":
        return settings.aiStudioKey || settings.apiKey;
      case "openrouter":
        return settings.openrouterKey || settings.apiKey;
      case "xai":
        return settings.xaiKey || settings.apiKey;
      case "kilocode":
        return settings.kilocodeKey || settings.apiKey;
      case "custom":
        return settings.customPassword || settings.apiKey;
      default:
        return settings.apiKey;
    }
  };

  const handleModelChange = (modelId: string) => {
    const model = MODELS[modelId];
    setSelectedModel(modelId);
    const updates: { selectedModel: string; selectedEndpoint?: EndpointType } = {
      selectedModel: modelId,
    };
    if (model && !model.endpointSupport.includes(selectedEndpoint)) {
      const nextEndpoint = model.endpointSupport[0];
      setSelectedEndpoint(nextEndpoint);
      updates.selectedEndpoint = nextEndpoint;
    }
    if (model?.defaultThinkingLevel) {
      setThinkingLevel(model.defaultThinkingLevel);
    }
    updateSettings(updates);
  };

  const handleEndpointChange = (endpoint: EndpointType) => {
    setSelectedEndpoint(endpoint);
    const updates: { selectedEndpoint: EndpointType; selectedModel?: string } = {
      selectedEndpoint: endpoint,
    };
    const model = MODELS[selectedModel];
    if (model && !model.endpointSupport.includes(endpoint)) {
      const firstAvailable = Object.values(MODELS).find((m) =>
        m.endpointSupport.includes(endpoint) && isChatModel(m)
      );
      if (firstAvailable) {
        setSelectedModel(firstAvailable.id);
        updates.selectedModel = firstAvailable.id;
      }
    }
    if (endpoint === "ai_studio") {
      setUseGrounding(false);
    }
    updateSettings(updates);
  };

  const handleSelectProject = (name: string | null) => {
    setActiveProject(name);
    updateSettings({ activeProject: name || undefined });
  };

  // Hooks must stay above the early return below.
  // The model can change without going through the model menu (endpoint switch,
  // startup fallback). Don't carry over a thinking level the new model rejects.
  useEffect(() => {
    if (!thinkingLevelsFor(selectedModel).includes(thinkingLevel)) {
      setThinkingLevel(MODELS[selectedModel]?.defaultThinkingLevel ?? "high");
    }
  }, [selectedModel, thinkingLevel]);

  if (loading) {
    return (
      <div className="min-h-screen flex items-center justify-center theme-bg">
        <div className="theme-text-muted">Loading...</div>
      </div>
    );
  }

  const currentModel = MODELS[selectedModel];
  // On a custom endpoint the typed model name is what gets sent; its price is unknown.
  const chatModel =
    selectedEndpoint === "custom" && currentModel
      ? {
          ...currentModel,
          modelId: customModel.trim(),
          displayName: customModel.trim() || "Custom model",
          pricing: { input: 0, output: 0 },
        }
      : currentModel;

  return (
    <div className="h-screen flex flex-col theme-bg overflow-hidden">
      <Header
        activeTab={activeTab}
        onTabChange={setActiveTab}
        onShowSettings={() => setShowSettings(true)}
        onShowProjects={() => setShowProjects(true)}
        onShowAbout={() => setShowAbout(true)}
        activeProject={activeProject}
      />

      <div className="theme-surface border-b theme-border px-6 py-3">
        {activeTab === "chat" ? (
          <>
          <ModelSelector
            selectedModel={selectedModel}
            selectedEndpoint={selectedEndpoint}
            use1MContext={use1MContext}
            useMemory={useMemory}
            useGrounding={useGrounding}
            thinkingLevel={thinkingLevel}
            customUrl={customUrl}
            customModel={customModel}
            customLogin={settings.customLogin || ""}
            customPassword={settings.customPassword || ""}
            onModelChange={handleModelChange}
            onEndpointChange={handleEndpointChange}
            onUse1MContextChange={setUse1MContext}
            onUseMemoryChange={setUseMemory}
            onUseGroundingChange={setUseGrounding}
            onThinkingLevelChange={setThinkingLevel}
            onCustomUrlChange={setCustomUrl}
            onCustomModelChange={setCustomModel}
            onCustomLoginChange={(login) => updateSettings({ customLogin: login })}
            onCustomPasswordChange={(password) => updateSettings({ customPassword: password })}
          />
          <DocLink url="https://ai.google.dev/gemini-api/docs" />
          </>
        ) : activeTab === "image" ? (
          <div className="flex items-center gap-4">
            <span className="text-2xl">🍌</span>
            <div className="inline-flex rounded-lg border theme-border p-0.5 gap-0.5">
              <button
                onClick={() => setSelectedImageModel("nano-banana-pro")}
                className={`px-4 py-1.5 rounded-md text-sm font-medium transition-all ${
                  selectedImageModel === "nano-banana-pro"
                    ? "bg-yellow-400 text-yellow-950 shadow-sm ring-1 ring-yellow-500/30"
                    : "theme-text-muted hover:theme-text"
                }`}
              >
                Pro
              </button>
              <button
                onClick={() => setSelectedImageModel("nano-banana-3")}
                className={`px-4 py-1.5 rounded-md text-sm font-medium transition-all ${
                  selectedImageModel === "nano-banana-3"
                    ? "bg-orange-500 text-orange-950 shadow-sm ring-1 ring-orange-600/30"
                    : "theme-text-muted hover:theme-text"
                }`}
              >
                v3
              </button>
              <button
                onClick={() => setSelectedImageModel("nano-banana-2-1")}
                className={`px-4 py-1.5 rounded-md text-sm font-medium transition-all ${
                  selectedImageModel === "nano-banana-2-1"
                    ? "bg-amber-500 text-amber-950 shadow-sm ring-1 ring-amber-600/30"
                    : "theme-text-muted hover:theme-text"
                }`}
              >
                v2.1
              </button>
              <button
                onClick={() => setSelectedImageModel("nano-banana-2")}
                className={`px-4 py-1.5 rounded-md text-sm font-medium transition-all ${
                  selectedImageModel === "nano-banana-2"
                    ? "bg-orange-400 text-orange-950 shadow-sm ring-1 ring-orange-500/30"
                    : "theme-text-muted hover:theme-text"
                }`}
              >
                v2
              </button>
              <button
                onClick={() => setSelectedImageModel("nano-banana-2-lite")}
                className={`px-4 py-1.5 rounded-md text-sm font-medium transition-all ${
                  selectedImageModel === "nano-banana-2-lite"
                    ? "bg-lime-400 text-lime-950 shadow-sm ring-1 ring-lime-500/30"
                    : "theme-text-muted hover:theme-text"
                }`}
              >
                v2 Lite
              </button>
            </div>
            <div className="text-xs theme-text-muted italic">
              {MODELS[selectedImageModel]?.description}
            </div>
            <DocLink url="https://ai.google.dev/gemini-api/docs/image-generation" />
          </div>
        ) : activeTab === "research" ? (
          <div className="flex items-center gap-3">
            <span className="text-2xl">🔬</span>
            <div>
              <div className="text-lg font-medium theme-text">Gemini Deep Research</div>
              <div className="text-sm theme-text-muted">Multi-step web research agent with source synthesis</div>
              <DocLink url="https://ai.google.dev/gemini-api/docs/deep-research" />
            </div>
          </div>
        ) : activeTab === "parser" ? (
          <div className="flex items-center gap-3">
            <span className="text-2xl">📄</span>
            <div>
              <div className="text-lg font-medium theme-text">Gemini Layout Parser</div>
              <div className="text-sm theme-text-muted">Document OCR, RAG chunking, and structured data extraction</div>
              <DocLink url="https://ai.google.dev/gemini-api/docs/document-processing" />
            </div>
          </div>
        ) : activeTab === "rag" ? (
          <div className="flex items-center gap-3">
            <span className="text-2xl">🧠</span>
            <div>
              <div className="text-lg font-medium theme-text">Knowledge Base (RAG)</div>
              <div className="text-sm theme-text-muted">Gemini File Search with Gemini 2 Embeddings. Index text, PDFs, images, audio, and video. Indexes survive the 48h raw file expiry but can be manually removed.</div>
              <DocLink url="https://ai.google.dev/gemini-api/docs/file-search" />
            </div>
          </div>
        ) : activeTab === "video" ? (
          <div className="flex items-center gap-3">
            <span className="text-2xl">🎬</span>
            <div>
              <div className="text-lg font-medium theme-text">Veo Video Generation</div>
              <div className="text-sm theme-text-muted">Generate videos with Veo 3.1, Fast, or Lite models</div>
              <DocLink url="https://ai.google.dev/gemini-api/docs/video" />
            </div>
          </div>
        ) : activeTab === "live" ? (
          <div className="flex items-center gap-3">
            <span className="text-2xl">🎙️</span>
            <div>
              <div className="text-lg font-medium theme-text">Gemini Live</div>
              <div className="text-sm theme-text-muted">Voice conversation via <span className="font-mono text-xs">gemini-live-1</span> or real-time translation across 70+ languages via <span className="font-mono text-xs">gemini-4-live-translate</span></div>
              <DocLink url="https://ai.google.dev/gemini-api/docs/live-api" />
            </div>
          </div>
        ) : activeTab === "stt" ? (
          <div className="flex items-center gap-3">
            <span className="text-2xl">📝</span>
            <div>
              <div className="text-lg font-medium theme-text">Speech to Text</div>
              <div className="text-sm theme-text-muted">Transcribe recorded, uploaded, or live audio in up to 93 languages via <span className="font-mono text-xs">gemini-transcribe-1</span> / <span className="font-mono text-xs">gemini-transcribe-live-1</span></div>
              <DocLink url="https://ai.google.dev/gemini-api/docs/transcribe" />
            </div>
          </div>
        ) : activeTab === "tts" ? (
          <div className="flex items-center gap-3">
            <span className="text-2xl">🔊</span>
            <div>
              <div className="text-lg font-medium theme-text">Gemini Text-to-Speech</div>
              <div className="text-sm theme-text-muted">Generate expressive speech with 30 voices using <span className="font-mono text-xs">gemini-3.8-flash-tts</span> / <span className="font-mono text-xs">gemini-3.8-flash-lite-tts</span></div>
              <DocLink url="https://ai.google.dev/gemini-api/docs/speech-generation" />
            </div>
          </div>
        ) : (
          <div className="flex items-center gap-3">
            <span className="text-2xl">🖥️</span>
            <div>
              <div className="text-lg font-medium theme-text">Vibe Coding Agent</div>
              <div className="text-sm theme-text">Build & modify code with AI tool use — reads, writes, runs commands, and iterates</div>
              <DocLink url="https://ai.google.dev/gemini-api/docs/code-execution" />
            </div>
          </div>
        )}
      </div>

      <main className="flex-1 overflow-hidden flex flex-col">
        {activeTab === "chat" ? (
          <>
            <SessionTabs
              sessions={sessions}
              activeSessionId={activeSessionId}
              onSelectSession={setActiveSessionId}
              onCreateSession={createSession}
              onDeleteSession={deleteSession}
              onRenameSession={renameSession}
            />
            <ChatPanel
              messages={messages}
              isLoading={isLoading}
              error={error}
              model={chatModel}
              endpoint={selectedEndpoint}
              apiKey={getApiKeyForEndpoint(selectedEndpoint)}
              projectId={settings.projectId}
              use1MContext={use1MContext}
              useMemory={useMemory}
              useGrounding={useGrounding}
              thinkingLevel={currentModel?.supportsDeepThinking ? thinkingLevel : "none"}
              includeThoughts={true}
              activeProject={activeProject}
              lastTokenUsage={lastTokenUsage}
              totalTokens={totalTokens}
              lastRawJson={lastRawJson}
              customUrl={customUrl}
              customLogin={settings.customLogin}
              customPassword={settings.customPassword}
              onSendMessage={sendMessage}
              onClearMessages={clearMessages}
              onStopGeneration={stopGeneration}
            />
          </>
        ) : activeTab === "image" ? (
          <ImageGenerator
            apiKey={settings.aiStudioKey || settings.apiKey}
            onGenerateImage={generateImage}
            generatedImages={generatedImages}
            imagePrompts={imagePrompts}
            isLoading={isImageLoading}
            error={imageError}
            activeProject={activeProject}
            onDeleteImage={deleteImage}
            onClearImages={_clearImages}
            imageModelId={MODELS[selectedImageModel]?.aiStudioModelId}
            imageModelName={MODELS[selectedImageModel]?.displayName}
            imageSizes={MODELS[selectedImageModel]?.imageSizes}
            altModelId={MODELS[IMAGE_REDRAW_MODEL[selectedImageModel]]?.aiStudioModelId}
            altModelName={MODELS[IMAGE_REDRAW_MODEL[selectedImageModel]]?.displayName}
          />
        ) : activeTab === "research" ? (
          <>
            <ResearchSessionTabs
              sessions={researchSessions.sessions}
              activeSessionId={researchSessions.activeSessionId}
              onSelectSession={researchSessions.setActiveSessionId}
              onCreateSession={researchSessions.createSession}
              onDeleteSession={researchSessions.deleteSession}
              onRenameSession={researchSessions.renameSession}
            />
            <DeepResearchPanel
              apiKey={settings.aiStudioKey || settings.apiKey}
              activeProject={activeProject}
              mcpServers={settings.mcpServers}
              research={researchSessions}
            />
          </>
        ) : null}
        <div className={activeTab === "parser" ? "flex flex-col flex-1 min-h-0" : "hidden"}>
          <LayoutParserPanel
            apiKey={settings.aiStudioKey || settings.apiKey}
            activeProject={activeProject}
          />
        </div>
        <div className={activeTab === "code" ? "flex flex-col flex-1 min-h-0" : "hidden"}>
          <CodingAgentPanel
            apiKey={settings.apiKey}
            projectId={settings.projectId}
            selectedModel={currentModel}
            selectedEndpoint={selectedEndpoint}
            activeProject={activeProject}
            agentTimeout={settings.agentTimeout}
          />
        </div>
        <div className={activeTab === "video" ? "flex flex-col flex-1 min-h-0" : "hidden"}>
          <VeoPanel
            apiKey={settings.aiStudioKey || settings.apiKey}
            projectId={settings.projectId}
            activeProject={activeProject}
          />
        </div>
        <div className={activeTab === "rag" ? "flex flex-col flex-1 min-h-0" : "hidden"}>
          <KnowledgeBasePanel
            apiKey={settings.aiStudioKey || settings.apiKey}
          />
        </div>
        <div className={activeTab === "live" ? "flex flex-col flex-1 min-h-0" : "hidden"}>
          <GeminiLivePanel
            apiKey={settings.aiStudioKey || settings.apiKey}
          />
        </div>
        <div className={activeTab === "stt" ? "flex flex-col flex-1 min-h-0" : "hidden"}>
          <SpeechToTextPanel
            apiKey={settings.aiStudioKey || settings.apiKey}
            projectId={settings.projectId}
            activeProject={activeProject}
          />
        </div>
        <div className={activeTab === "tts" ? "flex flex-col flex-1 min-h-0" : "hidden"}>
          <GeminiTTSPanel
            apiKey={settings.aiStudioKey || settings.apiKey}
          />
        </div>
      </main>

      {showSettings && (
        <SettingsPanel
          settings={settings}
          onUpdateSettings={updateSettings}
          onSaveApiKey={saveApiKey}
          onClose={() => setShowSettings(false)}
        />
      )}

      {showProjects && (
        <ProjectsPanel
          activeProject={activeProject}
          onSelectProject={handleSelectProject}
          onClose={() => setShowProjects(false)}
        />
      )}

      {showAbout && (
        <AboutPanel onClose={() => setShowAbout(false)} />
      )}
    </div>
  );
}

function AboutPanel({ onClose }: { onClose: () => void }) {
  const [version, setVersion] = useState("...");
  
  useEffect(() => {
    import("@tauri-apps/api/app").then(({ getVersion }) => {
      getVersion().then(setVersion);
    });
  }, []);

  return (
    <div className="fixed inset-0 bg-black/50 flex items-center justify-center z-50">
      <div className="bg-white dark:bg-tokyo-surface rounded-xl shadow-2xl w-full max-w-2xl mx-4 overflow-hidden max-h-[80vh] flex flex-col">
        <div className="px-6 py-4 border-b border-gray-200 dark:border-tokyo-border flex items-center justify-between">
          <h2 className="text-lg font-semibold text-gray-900 dark:text-tokyo-text">
            About Gemini Workbench
          </h2>
          <button
            onClick={onClose}
            className="text-gray-500 hover:text-gray-700 dark:text-tokyo-muted dark:hover:text-tokyo-text"
          >
            <svg className="w-5 h-5" fill="none" stroke="currentColor" viewBox="0 0 24 24">
              <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M6 18L18 6M6 6l12 12" />
            </svg>
          </button>
        </div>

        <div className="p-6 overflow-y-auto space-y-6">
          <div className="text-center">
            <div className="text-4xl mb-2">🧠</div>
            <h3 className="text-xl font-bold bg-gradient-to-r from-indigo-500 to-purple-500 bg-clip-text text-transparent">
              Gemini Workbench
            </h3>
            <p className="text-sm text-gray-500 dark:text-tokyo-muted mt-1">Version {version}</p>
            <p className="text-xs text-gray-400 dark:text-tokyo-muted">Built {__BUILD_DATE__}</p>
          </div>

          <div className="space-y-4">
            <div>
              <h4 className="font-semibold text-gray-800 dark:text-tokyo-text mb-2">AI Models</h4>
              <ul className="text-sm text-gray-700 dark:text-gray-300 space-y-1">
                <li>• Claude Opus 5.5, Fable 5.2, Sonnet 5.5, Haiku 5.5 (plus 4.8 Opus, 4.6 Sonnet, 4.5 Haiku) — Anthropic models via Vertex AI</li>
                <li>• Gemini Helium, Gemini 4 Carbon, Neon, Hydrogen & Argon, Gemini 3.1–3.8 Pro & Flash (incl. Flash-Lite & Flash Cyber) - Google's multimodal AI</li>
                <li>• Gemini 3.1 Pro Deep Think - Extended reasoning (AI Studio)</li>
                <li>• Grok 4.7/4.6/4.5 - xAI models with configurable reasoning</li>
                <li>• GPT-6.1 Sol, GPT-4o, Llama 4 Maverick, DeepSeek V4 Pro - via OpenRouter</li>
                <li>• Nano Banana Pro / 3 / 2.1 / 2 - Image generation and editing</li>
              </ul>
            </div>

            <div>
              <h4 className="font-semibold text-gray-800 dark:text-tokyo-text mb-2">Endpoints</h4>
              <ul className="text-sm text-gray-700 dark:text-gray-300 space-y-1">
                <li>• Vertex AI - Google Cloud enterprise endpoint</li>
                <li>• AI Studio - Google's free API endpoint</li>
                <li>• OpenRouter - Access 100+ models with one API key</li>
                <li>• xAI - Grok models with real-time X data</li>
                <li>• Kilo Code - Coding-optimized model access</li>
                <li>• Custom - Connect to any OpenAI-compatible API</li>
              </ul>
            </div>

            <div>
              <h4 className="font-semibold text-gray-800 dark:text-tokyo-text mb-2">Features</h4>
              <ul className="text-sm text-gray-700 dark:text-gray-300 space-y-1">
                <li>• Multiple prompt sessions with tabs (Ctrl+T new, Ctrl+W close)</li>
                <li>• File attachments (text, images, PDFs)</li>
                <li>• Token tracking with cost estimation</li>
                <li>• Project management - organize outputs into folders</li>
                <li>• Copy/Save messages with one click</li>
                <li>• Raw JSON response viewer</li>
                <li>• Three themes: Light, Tokyo Night, Dark</li>
                <li>• Customizable fonts and sizes</li>
              </ul>
            </div>

            <div>
              <h4 className="font-semibold text-gray-800 dark:text-tokyo-text mb-2">Model Options</h4>
              <ul className="text-sm text-gray-700 dark:text-gray-300 space-y-1">
                <li>• 1M Context - Extended context window for large documents</li>
                <li>• Memory - Claude models remember across conversations</li>
                <li>• Grounding - Web search for up-to-date information</li>
                <li>• Deep Thinking - Extended reasoning for complex problems</li>
              </ul>
            </div>

            <div className="bg-purple-50 dark:bg-purple-900/20 rounded-lg p-3">
              <h4 className="font-semibold text-purple-800 dark:text-purple-200 mb-2">Deep Think vs Deep Research</h4>
              <ul className="text-sm text-purple-700 dark:text-purple-300 space-y-2">
                <li><strong>🧠 Deep Think</strong> - A model capability that enables extended internal reasoning before responding. Available on Gemini 3.1 Pro Deep Think, DeepSeek R1, and Grok models. Uses chain-of-thought to solve complex problems. Select from Prompt tab with AI Studio endpoint.</li>
                <li><strong>🔬 Deep Research</strong> - Multi-step web research agent with Standard/Max modes, collaborative planning, visualizations, knowledge base, MCP servers, and file attachments.</li>
              </ul>
            </div>

            <div>
              <h4 className="font-semibold text-gray-800 dark:text-tokyo-text mb-2">Keyboard Shortcuts</h4>
              <ul className="text-sm text-gray-700 dark:text-gray-300 space-y-1">
                <li>• Ctrl/Cmd + Enter - Send message</li>
                <li>• Ctrl/Cmd + T - New prompt session</li>
                <li>• Ctrl/Cmd + W - Close current session</li>
              </ul>
            </div>

            <div className="bg-indigo-50 dark:bg-indigo-900/20 rounded-lg p-3">
              <h4 className="font-semibold text-indigo-800 dark:text-indigo-200 mb-2">Token Approximation</h4>
              <ul className="text-sm text-indigo-700 dark:text-indigo-300 space-y-1">
                <li>• 1 token ≈ 4 characters (English)</li>
                <li>• 1 token ≈ 0.75 words</li>
                <li>• 100 tokens ≈ 75 words</li>
                <li>• 1,000 tokens ≈ 750 words (1-2 pages)</li>
                <li>• 1M tokens ≈ 750,000 words (several books)</li>
              </ul>
            </div>
          </div>

          <div className="text-center text-xs text-gray-400 dark:text-tokyo-muted pt-4 border-t border-gray-200 dark:border-tokyo-border">
            Built with Tauri, React, Rust, and Bun. API keys are encrypted locally.
          </div>
        </div>
      </div>
    </div>
  );
}

function SessionTabs({
  sessions,
  activeSessionId,
  onSelectSession,
  onCreateSession,
  onDeleteSession,
  onRenameSession,
}: {
  sessions: ChatSession[];
  activeSessionId: string;
  onSelectSession: (id: string) => void;
  onCreateSession: () => void;
  onDeleteSession: (id: string) => void;
  onRenameSession: (id: string, name: string) => void;
}) {
  const [editingId, setEditingId] = useState<string | null>(null);
  const [editName, setEditName] = useState("");

  const handleRightClick = (e: React.MouseEvent, session: ChatSession) => {
    e.preventDefault();
    setEditingId(session.id);
    setEditName(session.name);
  };

  const handleRenameSubmit = (id: string) => {
    if (editName.trim()) {
      onRenameSession(id, editName.trim());
    }
    setEditingId(null);
  };

  return (
    <div className="flex items-center gap-1 px-4 py-2 theme-surface border-b theme-border overflow-x-auto">
      {sessions.map((session) => (
        <div
          key={session.id}
          className={`group flex items-center gap-2 px-3 py-1.5 rounded-lg text-sm cursor-pointer transition-colors ${activeSessionId === session.id
            ? "theme-accent-bg text-white"
            : "theme-hover theme-text"
            }`}
          onClick={() => onSelectSession(session.id)}
          onContextMenu={(e) => handleRightClick(e, session)}
        >
          {editingId === session.id ? (
            <input
              type="text"
              value={editName}
              onChange={(e) => setEditName(e.target.value)}
              onBlur={() => handleRenameSubmit(session.id)}
              onKeyDown={(e) => {
                if (e.key === "Enter") handleRenameSubmit(session.id);
                if (e.key === "Escape") setEditingId(null);
              }}
              onClick={(e) => e.stopPropagation()}
              autoFocus
              className="w-24 px-1 py-0 text-sm theme-surface theme-text border theme-border rounded outline-none"
            />
          ) : (
            <span className="truncate max-w-[100px]">{session.name}</span>
          )}
          {sessions.length > 1 && editingId !== session.id && (
            <button
              onClick={(e) => {
                e.stopPropagation();
                onDeleteSession(session.id);
              }}
              className={`opacity-0 group-hover:opacity-100 transition-opacity ${activeSessionId === session.id ? "text-white/70 hover:text-white" : "theme-text-muted"
                }`}
            >
              <svg className="w-3.5 h-3.5" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M6 18L18 6M6 6l12 12" />
              </svg>
            </button>
          )}
        </div>
      ))}
      <button
        onClick={onCreateSession}
        className="flex items-center gap-1 px-3 py-1.5 rounded-lg text-sm theme-text-muted theme-hover transition-colors"
      >
        <svg className="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24">
          <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M12 4v16m8-8H4" />
        </svg>
        New
      </button>
    </div>
  );
}

export default App;
