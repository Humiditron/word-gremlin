export interface SkinStateConfig {
  sheet: string;
  frames: number;
  loop: boolean;
  next?: string;
}

export interface SkinManifest {
  schema_version: number;
  id: string;
  name: string;
  author: string;
  frame_width: number;
  frame_height: number;
  fps: number;
  states: Record<string, SkinStateConfig>;
  anchors: {
    mascot_origin: [number, number];
    bubble_offset: [number, number];
    chat_offset: [number, number];
  };
  persona: {
    system_prompt: string;
    voice?: string | null;
  };
}

export interface LoadedSkin {
  manifest: SkinManifest;
  theme_css: string;
  sprites_data_urls: Record<string, string>;
}

export interface SkinPreview {
  id: string;
  name: string;
  frame_width: number;
  frame_height: number;
  idle_frames: number;
  idle_sheet_data_url: string;
}

export interface ThemeColorSettings {
  hue_cycle: boolean;
  custom_enabled: boolean;
  hue: number;
  saturation: number;
  value: number;
  cycle_seconds: number;
}

export interface DictEntry {
  word: string;
  pos: string;
  ipa: string;
  definition: string;
  synonyms: string;
}

export interface LexicalIssue {
  start: number;
  end: number;
  original: string;
  suggestion: string;
  message: string;
  kind: string;
  alternatives?: string[];
}

export interface RemoteModelInfo {
  id: string;
  name: string;
}

export interface RemoteProviderSettings {
  base_url: string;
  model: string;
  api_key_env: string;
  api_key: string;
  max_tokens: number;
  has_env_key: boolean;
}

export interface LocalBackendInfo {
  name: string;
  server_exe: string;
  n_gpu_layers: number;
  available: boolean;
  installable?: boolean;
  configured?: boolean;
}

export interface LlmSettings {
  provider: string;
  profile: string;
  active_backend: string;
  backends: LocalBackendInfo[];
  active_model_filename: string;
  remotes: Record<string, RemoteProviderSettings>;
}

export interface ModelProfileStatus {
  key: string;
  label: string;
  backend: string;
  n_gpu_layers: number;
  ctx_size: number;
  filename: string;
  size_hint: string;
  downloaded: boolean;
  active: boolean;
  source?: string;
}

export interface ModelDownloadProgress {
  key: string;
  filename: string;
  downloaded_bytes: number;
  total_bytes: number | null;
  percent: number | null;
  done: boolean;
}

export interface LexicalReport {
  skipped_as_noise: boolean;
  tier_used: number;
  elapsed_micros: number;
  original: string;
  corrected: string;
  issues: LexicalIssue[];
  dict_entry: DictEntry | null;
}

export interface SidecarStatus {
  running: boolean;
  healthy: boolean;
  model_name: string;
  endpoint: string;
  idle_seconds: number | null;
  preflight_ok: boolean;
  preflight_error: string | null;
}

export interface ToolCallRecord {
  timestamp_ms: number;
  source: string;
  tool_name: string;
  arguments: Record<string, unknown>;
  elapsed_ms: number;
  ok: boolean;
  output_preview: string;
}

export interface ChatReply {
  content: string;
  used_mcp_tools: boolean;
  tool_calls: ToolCallRecord[];
  resolved_model?: string;
}

export interface TtsVoiceOption {
  name: string;
  language: string;
  description: string;
}

export interface TtsStatus {
  enabled: boolean;
  auto_speak: boolean;
  loaded: boolean;
  model: string;
  quant: string;
  active_skin: string;
  skin_default_voice: string | null;
  voice: string;
  effective_voice: string;
  voices: TtsVoiceOption[];
  error: string | null;
}

export interface TtsDownloadProgress {
  filename: string;
  downloaded_bytes: number;
  total_bytes: number | null;
  percent: number | null;
  done: boolean;
}
