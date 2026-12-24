import { useState, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { save } from "@tauri-apps/plugin-dialog";
import { writeFile } from "@tauri-apps/plugin-fs";
import { Button } from "@/components/ui/button";
import { Textarea } from "@/components/ui/textarea";
import { Loader2, Download, Trash2, ExternalLink } from "lucide-react";

interface VeoPanelProps {
  apiKey: string;
  projectId: string;
  activeProject: string | null;
}

interface GeneratedVideo {
  id: string;
  prompt: string;
  model: string;
  durationSeconds: number;
  videoUrl?: string;
  videoData?: string;
  status: "generating" | "done" | "error";
  error?: string;
}

const VEO_MODELS = [
  {
    id: "veo-3.1-generate-preview",
    label: "Veo 3.1",
    desc: "Cinematic quality",
    durations: [4, 6, 8] as const,
  },
  {
    id: "veo-3.1-fast-generate-preview",
    label: "Veo 3.1 Fast",
    desc: "Speed-optimized",
    durations: [4, 6, 8] as const,
  },
  {
    id: "veo-3.1-lite-generate-preview",
    label: "Veo 3.1 Lite",
    desc: "Low cost, fast iteration",
    durations: [4, 6, 8] as const,
  },
] as const;

type VeoModelId = (typeof VEO_MODELS)[number]["id"];
type VeoDuration = (typeof VEO_MODELS)[number]["durations"][number];

function getModelConfig(modelId: VeoModelId) {
  return VEO_MODELS.find((m) => m.id === modelId) ?? VEO_MODELS[0];
}

export function VeoPanel({ apiKey, projectId, activeProject }: VeoPanelProps) {
  const [prompt, setPrompt] = useState("");
  const [videos, setVideos] = useState<GeneratedVideo[]>([]);
  const [loading, setLoading] = useState(false);
  const [aspectRatio, setAspectRatio] = useState<"16:9" | "9:16">("16:9");
  const [veoModel, setVeoModel] = useState<VeoModelId>(VEO_MODELS[0].id);
  const [durationSeconds, setDurationSeconds] = useState<VeoDuration>(8);
  const resultsEndRef = useRef<HTMLDivElement>(null);

  const selectedModel = getModelConfig(veoModel);

  const handleModelChange = (modelId: VeoModelId) => {
    setVeoModel(modelId);
    const durations = getModelConfig(modelId).durations;
    if (!durations.includes(durationSeconds)) {
      setDurationSeconds(durations[durations.length - 1]);
    }
  };

  const handleGenerate = async () => {
    if (!prompt.trim() || !apiKey) return;
    setLoading(true);
    const id = Date.now().toString();
    const newVideo: GeneratedVideo = {
      id,
      prompt: prompt.trim(),
      model: veoModel,
      durationSeconds,
      status: "generating",
    };
    setVideos((prev) => [newVideo, ...prev]);

    try {
      const result = await invoke<Record<string, unknown>>("veo_generate_video", {
        apiKey,
        projectId,
        prompt: prompt.trim(),
        aspectRatio,
        model: veoModel,
        durationSeconds,
      });

      setVideos((prev) =>
        prev.map((v) =>
          v.id === id
            ? { ...v, status: "done", videoUrl: result.videoUrl as string, videoData: result.videoData as string }
            : v
        )
      );
    } catch (e) {
      setVideos((prev) =>
        prev.map((v) => (v.id === id ? { ...v, status: "error", error: String(e) } : v))
      );
    } finally {
      setLoading(false);
    }
  };

  const handleSave = async (video: GeneratedVideo) => {
    if (!video.videoData) return;
    try {
      if (activeProject) {
        const timestamp = new Date().toISOString().replace(/[:.]/g, "-").slice(0, 19);
        const projectPath = await invoke<string>("get_project_path", { projectName: activeProject });
        await invoke("save_binary_to_project", {
          projectPath,
          subfolder: "outputs",
          filename: `veo-${timestamp}.mp4`,
          contentBase64: video.videoData,
        });
      } else {
        const path = await save({
          defaultPath: `veo-video-${video.id}.mp4`,
          filters: [{ name: "Video", extensions: ["mp4"] }],
        });
        if (path) {
          const bytes = Uint8Array.from(atob(video.videoData), (c) => c.charCodeAt(0));
          await writeFile(path, bytes);
        }
      }
    } catch (e) {
      console.error("Failed to save video:", e);
    }
  };

  const handleDelete = (id: string) => {
    setVideos((prev) => prev.filter((v) => v.id !== id));
  };

  return (
    <div className="flex flex-col flex-1 min-h-0">
      <div className="flex-1 overflow-y-auto p-4 scrollbar-thin min-h-0">
        {videos.length === 0 ? (
          <div className="flex flex-col items-center justify-center h-full text-gray-400 dark:text-tokyo-muted gap-6">
            <div className="text-8xl">🎬</div>
            <div className="text-center">
              <div className="text-2xl font-semibold">Veo 3.1</div>
              <div className="text-lg mt-1">Generate videos from text prompts</div>
              <div className="text-base mt-4 max-w-lg text-center leading-relaxed text-gray-500">
                <a
                  href="https://ai.google.dev/gemini-api/docs/video"
                  target="_blank"
                  rel="noopener noreferrer"
                  className="inline-flex items-center gap-1 text-blue-500 hover:text-blue-600"
                >
                  <ExternalLink className="h-3.5 w-3.5" />
                  Google Docs
                </a>
              </div>
            </div>
          </div>
        ) : (
          <div className="space-y-4">
            {videos.map((video) => (
              <div key={video.id} className="rounded-xl border theme-border theme-surface overflow-hidden">
                <div className="p-3 border-b theme-border">
                  <div className="text-sm theme-text font-medium truncate">{video.prompt}</div>
                  <div className="text-xs theme-text-muted mt-0.5 font-mono">
                    {video.model} · {video.durationSeconds}s
                  </div>
                </div>
                <div className="p-3">
                  {video.status === "generating" ? (
                    <div className="flex items-center justify-center py-12 gap-2 theme-text-muted text-sm">
                      <Loader2 className="h-5 w-5 animate-spin" />
                      Generating video... this may take a few minutes
                    </div>
                  ) : video.status === "error" ? (
                    <div className="text-red-500 text-sm py-4 px-2">{video.error}</div>
                  ) : video.videoUrl ? (
                    <video
                      src={video.videoUrl}
                      controls
                      className="w-full rounded-lg max-h-[400px]"
                    />
                  ) : video.videoData ? (
                    <video
                      src={`data:video/mp4;base64,${video.videoData}`}
                      controls
                      className="w-full rounded-lg max-h-[400px]"
                    />
                  ) : null}
                </div>
                <div className="flex items-center gap-2 px-3 pb-3">
                  {video.status === "done" && video.videoData && (
                    <button
                      onClick={() => handleSave(video)}
                      className="flex items-center gap-1 px-3 py-1.5 text-xs rounded-lg theme-hover theme-text-muted hover:theme-text"
                    >
                      <Download className="h-3.5 w-3.5" />
                      Save
                    </button>
                  )}
                  <div className="flex-1" />
                  <button
                    onClick={() => handleDelete(video.id)}
                    className="flex items-center gap-1 px-3 py-1.5 text-xs rounded-lg hover:bg-red-100 dark:hover:bg-red-900/30 text-red-500"
                  >
                    <Trash2 className="h-3.5 w-3.5" />
                    Remove
                  </button>
                </div>
              </div>
            ))}
          </div>
        )}
        <div ref={resultsEndRef} />
      </div>

      <div className="border-t theme-border p-3 theme-surface space-y-2">
        <div className="flex gap-3 items-center flex-wrap">
          <div className="flex items-center gap-1.5">
            <span className="text-xs font-medium theme-text">Model:</span>
            <div className="flex gap-1 flex-wrap">
              {VEO_MODELS.map((m) => (
                <button
                  key={m.id}
                  onClick={() => handleModelChange(m.id)}
                  title={m.desc}
                  className={`px-2 py-1 text-xs rounded-md transition-colors ${
                    veoModel === m.id
                      ? "bg-indigo-100 dark:bg-indigo-900/40 text-indigo-700 dark:text-indigo-300 font-medium"
                      : "theme-text-muted hover:bg-gray-100 dark:hover:bg-gray-800"
                  }`}
                >
                  {m.label}
                </button>
              ))}
            </div>
          </div>
          <div className="flex items-center gap-1.5">
            <span className="text-xs font-medium theme-text">Aspect:</span>
            <div className="flex gap-1">
              {(["16:9", "9:16"] as const).map((ratio) => (
                <button
                  key={ratio}
                  onClick={() => setAspectRatio(ratio)}
                  className={`px-2 py-1 text-xs rounded-md transition-colors ${
                    aspectRatio === ratio
                      ? "bg-indigo-100 dark:bg-indigo-900/40 text-indigo-700 dark:text-indigo-300 font-medium"
                      : "theme-text-muted hover:bg-gray-100 dark:hover:bg-gray-800"
                  }`}
                >
                  {ratio}
                </button>
              ))}
            </div>
          </div>
          <div className="flex items-center gap-1.5">
            <span className="text-xs font-medium theme-text">Length:</span>
            <div className="flex gap-1">
              {selectedModel.durations.map((duration) => (
                <button
                  key={duration}
                  onClick={() => setDurationSeconds(duration)}
                  className={`px-2 py-1 text-xs rounded-md transition-colors ${
                    durationSeconds === duration
                      ? "bg-indigo-100 dark:bg-indigo-900/40 text-indigo-700 dark:text-indigo-300 font-medium"
                      : "theme-text-muted hover:bg-gray-100 dark:hover:bg-gray-800"
                  }`}
                >
                  {duration}s
                </button>
              ))}
            </div>
          </div>
        </div>
        <div className="flex gap-2 items-start">
          <Textarea
            value={prompt}
            onChange={(e: React.ChangeEvent<HTMLTextAreaElement>) => setPrompt(e.target.value)}
            placeholder="Describe the video you want to generate..."
            className="flex-1 resize-none text-sm min-h-[80px]"
            rows={3}
          />
          <Button
            onClick={handleGenerate}
            disabled={!prompt.trim() || !apiKey || loading}
            size="sm"
            className="h-10 px-4"
          >
            {loading ? <Loader2 className="h-4 w-4 animate-spin" /> : "Generate"}
          </Button>
        </div>
      </div>
    </div>
  );
}
