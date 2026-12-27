/*
######################################################
||                                                  ||
||  File:       types.ts                            ||
||  Abstract:   Shared frontend & IPC contracts.    ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

export interface SkinStateConfig {
  frames: number;
  loop: boolean;
  next?: string;
  pattern: string;
}

export interface SkinVoiceParams {
  speed?: number | null;
  temperature?: number | null;
  sampler_decode_steps?: number | null;
  noise_clamp?: number | null;
  eos_threshold?: number | null;
  frames_after_eos?: number | null;
}

export interface SkinManifest {
  schema_version: number;
  id: string;
  name: string;
  author: string;
  frame_width: number;
  frame_height: number;
  fps: number;
  voice_bundled?: boolean;
  expressive_voice_bundled?: boolean;
  theme_path?: string | null;
  states: Record<string, SkinStateConfig>;
  anchors: {
    mascot_origin: [number, number];
    bubble_offset: [number, number];
    chat_offset: [number, number];
  };
  persona: {
    system_prompt: string;
    voice?: string | null;
    voice_params?: SkinVoiceParams | null;
  };
  hitbox_rects?: [number, number, number, number][];
}

export interface LoadedSkin {
  manifest: SkinManifest;
  theme_css: string;
  frame_urls: Record<string, string[]>;
}

export interface SkinPreview {
  id: string;
  name: string;
  frame_width: number;
  frame_height: number;
  idle_frames: number;
  idle_frame_url: string;
}

export interface ThemeColorSettings {
  hue_cycle: boolean;
  custom_enabled: boolean;
  hue: number;
  saturation: number;
  value: number;
  cycle_seconds: number;
  border_glow_enabled: boolean;
  border_glow_custom: boolean;
  sync_theme_glow: boolean;
  border_glow_hue: number;
  border_glow_intensity: number;
  border_glow_cycle: boolean;
  border_glow_cycle_seconds: number;
  transparency_enabled: boolean;
  window_opacity: number;
}

export interface DictSense {
  pos: string;
  domain: string;
  gloss: string;
  example: string;
}

export interface DictEntry {
  word: string;
  pos: string;
  ipa: string;
  definition: string;
  synonyms: string;
  lemma?: string;
  hyphenation?: string;
  senses?: DictSense[];
  antonyms?: string;
  related?: string;
  etymology?: string;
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
  supported_parameters?: string[];
  default_temperature?: number;
  default_top_p?: number;
  default_top_k?: number;
  max_completion_tokens?: number;
}

export interface RemoteProviderSettings {
  base_url: string;
  model: string;
  api_key_env: string;
  api_key: string;
  temperature: number;
  top_k: number;
  top_p: number;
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
  active_backend: string;
  backends: LocalBackendInfo[];
  active_model_filename: string;
  port: number;
  extra_args: string;
  temperature: number;
  top_k: number;
  top_p: number;
  max_tokens: number;
  thinking_enabled: boolean;
  reasoning_budget: number;
  remotes: Record<string, RemoteProviderSettings>;
}

export interface SaveLlmSettingsParams {
  provider: string;
  baseUrl: string;
  model: string;
  apiKey: string;
  activeBackend?: string;
  port?: number;
  extraArgs?: string;
  temperature?: number;
  topK?: number;
  topP?: number;
  maxTokens?: number;
  reasoningBudget?: number;
  thinkingEnabled?: boolean;
}

export interface McpToolInfo {
  name: string;
  description: string;
  enabled: boolean;
  requires_web: boolean;
  requires_weather?: boolean;
}

export interface McpServerInfo {
  name: string;
  builtin: boolean;
  enabled: boolean;
  command: string;
  args: string[];
  tools: McpToolInfo[];
  error: string | null;
}

export interface McpOverview {
  enabled: boolean;
  allow_web: boolean;
  weather_configured?: boolean;
  builtin_servers: McpServerInfo[];
  user_servers: McpServerInfo[];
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

export type SkipReason =
  "empty" | "exceeds_byte_limit" | "code_or_url" | "high_symbol_density" | "code_block";

export interface LexicalReport {
  skipped_as_noise: boolean;
  skip_reason?: SkipReason | null;
  tier_used: number;
  elapsed_micros: number;
  original: string;
  corrected: string;
  issues: LexicalIssue[];
  dict_entry: DictEntry | null;
  smart_ranked?: boolean;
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
  tts_content?: string | null;
  used_mcp_tools: boolean;
  tool_calls: ToolCallRecord[];
  resolved_model?: string;
}

export interface TtsVoiceOption {
  name: string;
  label?: string;
  language: string;
  description: string;
}

export interface TtsParamOverrides {
  speed: boolean;
  temperature: boolean;
  sampler_decode_steps: boolean;
  noise_clamp: boolean;
  eos_threshold: boolean;
}

export interface TtsStatus {
  enabled: boolean;
  auto_speak: boolean;
  expressive_supported: boolean;
  expressive_enabled: boolean;
  expressive_model: string | null;
  expressive_steer_mode: string | null;
  expressive_hybrid_mode: string | null;
  dsp_profile: string;
  loaded: boolean;
  loading: boolean;
  model: string;
  quant: string;
  quantize_mimi: boolean;
  randomize_seed: boolean;
  flow_type: string;
  supports_decode_steps: boolean;
  default_temperature: number;
  default_eos_threshold: number;
  active_skin: string;
  skin_default_voice: string | null;
  voice: string;
  effective_voice: string;
  speed: number;
  temperature: number | null;
  sampler_decode_steps: number | null;
  noise_clamp: number | null;
  eos_threshold: number | null;
  overrides: TtsParamOverrides;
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

export interface BadgeAction {
  id: string;
  label: string;
  tooltip: string;
}

export interface WeatherForecastDay {
  date: string;
  symbol_code?: string;
  wmo_code?: number;
  label: string;
  hi: number;
  lo: number;
  precip_mm?: number | null;
  precip_pct?: number | null;
}

export interface WeatherAirQualitySummary {
  us_aqi?: number | null;
  pm2_5?: number | null;
  pm10?: number | null;
}

export interface WeatherBadgeDetails {
  schema_version: number;
  place: string;
  stale: boolean;
  fetched_at_unix_s: number;
  symbol_code?: string;
  wmo_code?: number;
  unit: "fahrenheit" | "celsius" | (string & {});
  air_quality?: WeatherAirQualitySummary | null;
  forecast_3day?: WeatherForecastDay[];
  attribution?: string;
  attribution_url?: string;
  license?: string;
}

export interface ExternalBadge {
  id: string;
  icon: string;
  text: string;
  tooltip: string;
  active: boolean;
  updated_at_ms?: number;
  click_action?: string | null;
  actions?: BadgeAction[];
  details?: WeatherBadgeDetails | Record<string, unknown> | null;
}

export interface WeatherSettings {
  latitude: number | null;
  longitude: number | null;
  place_label: string;
  unit: string;
  allow_web: boolean;
}

export interface GeocodeCandidate {
  name: string;
  admin1: string;
  country_code: string;
  latitude: number;
  longitude: number;
  timezone: string;
  label: string;
}

export interface RadioSettings {
  enabled: boolean;
  provider: string;
  username: string;
  password: string;
  has_password: boolean;
  has_env_user: boolean;
  has_env_password: boolean;
  default_station: string;
  autostart: boolean;
  squelch_on_speak: boolean;
  running: boolean;
  hash_path: string;
}

export interface StationEntry {
  id: string;
  name: string;
}

export interface RadioPlayerState {
  active: boolean;
  playing: boolean;
  paused: boolean;
  title: string;
  artist: string;
  album: string;
  station: string;
  station_id: string;
  artwork_url: string;
  stream_url: string;
  duration_sec: number;
  volume: number;
  loved: boolean;
  track_seq: number;
  available_stations: StationEntry[];
  last_error: string | null;
  updated_at_ms: number;
}

export type GremlinState =
  "idle" | "blink" | "sniff" | "smug" | "thinking" | "casting" | "fixed" | "drag";

export interface HitRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export type PanelsAction =
  | { type: "animator-state"; state: GremlinState; nextState?: GremlinState }
  | { type: "animator-demo"; state: GremlinState; loops: number }
  | { type: "apply-skin"; skin: LoadedSkin; preservePos: boolean; scale?: number }
  | { type: "skin-scale"; scale: number }
  | { type: "state-fps"; map: Record<string, number> }
  | { type: "bubble-auto-hide"; seconds: number }
  | { type: "quick-inspect"; report: LexicalReport }
  | { type: "speak-text"; text: string; sourceId?: string }
  | { type: "stop-speak" }
  | { type: "theme-color"; themeColor: ThemeColorSettings }
  | { type: "tts-auto-speak"; enabled: boolean }
  | { type: "radio-squelch"; enabled: boolean }
  | { type: "tts-status"; status: TtsStatus }
  | { type: "bubble-alert"; title: string; message: string; level?: "info" | "warn" | "error" };

export type MainEvent =
  | { type: "speak-state"; id: string | null }
  | { type: "tts-status"; status: TtsStatus }
  | { type: "mascot-origin"; x: number; y: number }
  | { type: "mascot-toggle-chat" }
  | { type: "radio-squelch"; squelched: boolean };
