# Gemini Workbench

A modern desktop AI assistant for interacting with Large Language Models on
**Google Cloud Vertex AI** and **AI Studio**, built with Tauri, React, and Rust.

## Tech Stack

- **Frontend**: React 18, TypeScript, Vite, Tailwind CSS
- **Backend**: Tauri 2.0 (Rust)
- **Package Manager**: bun (recommended), pnpm, or npm

<img width="1512" height="883" alt="Screenshot 2026-06-09 at 15 15 20" src="https://github.com/user-attachments/assets/db092d3e-752c-4099-a1a7-5c988576c806" />

## Features

### AI Models
- **Claude Opus 5.5, Fable 5.2, Sonnet 5.5 & Haiku 5.5**: Latest Anthropic models via Vertex AI (4.8 Opus, 4.6 Sonnet, and 4.5 Haiku still available)
- **Grok 4.7**: xAI frontier model with 500k context and configurable reasoning (via xAI, OpenRouter, Kilo Code)
- **Gemini 4 Carbon, Neon, Hydrogen & Argon**: Latest Gemini generation (AI Studio, OpenRouter, Kilo Code)
- **Gemini 3.1/3.5/3.6/3.7/3.8**: Pro, Flash, Flash-Lite, and Flash Cyber variants with grounding
- **Gemini Deep Research**: Multi-step web research agent
- **Nano Banana Pro / 3 / 2.1 / 2 / 2 Lite**: AI image generation and editing (2.1 adds mask-based editing and better subject consistency)

### Capabilities
- **Dual Endpoints**: Vertex AI, AI Studio, or Custom API
- **1M Context Window**: Extended context for Claude and Gemini
- **Memory Tool**: Claude models remember across conversations
- **Deep Thinking**: Extended reasoning for complex problems
- **Grounding**: Web search for up-to-date information
- **File Attachments**: Text, images, and PDFs
- **Gemini Live**: Real-time voice conversation with Gemini 3.8 Live, or Gemini 3.8 Live Extended Thinking (configurable background reasoning) for complex multi-step tasks, plus speech-to-speech translation via Gemini 3.5 Live Translate
- **Text to Speech**: Gemini 3.8 Flash TTS (most expressive, 130 languages) and Gemini 3.8 Flash-Lite TTS (fast, 101 languages) with per-turn style direction, inline vocal events like `<laugh>`, and multi-speaker dialogue
- **Knowledge Base (RAG)**: Gemini File Search stores plus a Gemini Embedding 2 similarity tester. For fully on-device embeddings, Google's open-weight [EmbeddingGemma 2](https://developers.googleblog.com/google-ai-edge-with-embeddinggemma-2/) (740M, multimodal) is the local alternative — it runs via LiteRT, MediaPipe, ONNX, GGUF or MLX and isn't served by the Gemini API, so the app doesn't call it
- **Speech to Text**: Gemini 3.5 Transcribe for recorded audio and Gemini 3.5 Transcribe Live for real-time captions (85+ languages, smart cleanup, speaker labels)

### Vibe Coding Agent
- **Agentic AI Coding**: Reads, writes, edits files and runs commands autonomously
- **Multi-Model Support**: Claude Opus 5.5, Fable 5.2, Sonnet 5.5, Haiku 5.5, Opus 4.8, Sonnet 4.6, Gemini 4 Carbon / Neon / Hydrogen / Argon, 3.8 Flash, Gemini 3.1 Pro, 3.5 Flash / Flash-Lite / Flash Cyber, 3.6 Flash, 3.7 Flash
- **Gemini 3.1 Pro Agent Tools**: Custom tools variant optimized for agentic workflows
- **Git Integration**: Push code to GitHub repos, init repos, commit and push
- **Iterative Development**: Ask for changes and fixes in follow-up prompts
- **Working Directory Picker**: Select output folder, create subdirectories
- **Tool Call Visualization**: Expandable cards showing each tool call and result

### Vibe Coding Agent Safety Guards

| Command | Allowed? | Reason |
|---|---|---|
| `rm`, `rm -rf` | Blocked | Deletes local files |
| `git rm` | Blocked | Deletes local files |
| `git rm --cached` | Allowed | Removes from repo only, keeps local |
| `git clean` | Blocked | Deletes local files |
| `gh repo delete` | Allowed | Remote only |
| `git push --force` | Allowed | Remote only |
| `write_file` (existing file) | Allowed | Auto-creates `.bak` backup first |

### Interface
- **Multiple Sessions**: Tabbed prompt sessions
- **Project Management**: Organize outputs into folders
- **Token Tracking**: Real-time usage with cost estimation
- **Three Themes**: Light, Tokyo Night, Dark
- **Customizable Fonts**: Multiple font options

## Token Approximation

- 1 token ≈ 4 characters (English)
- 1 token ≈ 0.75 words
- 1,000 tokens ≈ 750 words (1-2 pages)
- 1M tokens ≈ 750,000 words

## Quick Start

```bash
# Run development server
./run.sh

# Or manually:
bun install
bun run tauri:dev

# Build DMG
./build-dmg.sh

# Build and create GitHub release
./build-dmg.sh --release
```

## Requirements

- Node.js 18+ (or bun)
- Rust 1.70+
- bun, pnpm, or npm
- Google Cloud credentials (for Vertex AI)
- API key (for AI Studio)

## Secure Storage

API keys are encrypted using AES-256-GCM and stored at `~/.gemini-workbench/`. The encryption key is derived from your machine's hardware UUID, making stored keys non-transferable.

## Keyboard Shortcuts

| Shortcut | Action |
|----------|--------|
| Ctrl/Cmd + Enter | Send message |
| Ctrl/Cmd + T | New prompt session |
| Ctrl/Cmd + W | Close current session |
| Ctrl/Cmd + Shift + I | Toggle Developer Tools |

## Standalone App

The built DMG contains a self-contained `.app` bundle with all dependencies embedded. No Homebrew or external runtime required.

## Disclaimer

This is not an official Google product. All pricing shown is for estimation only.

---

**Version 0.0.8** - Built with Tauri, React, and Rust
