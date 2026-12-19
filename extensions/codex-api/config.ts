import {
  getSharedSettingsPath,
  readSettingsNamespace,
  writeSettingsNamespace,
} from "@99percentpeople/pi-shared-settings";

export type CodexSearchMode = "auto" | "cached" | "indexed" | "live";
export type CodexSearchContextSize = "low" | "medium" | "high";
export const CODEX_IMAGE_MODELS = ["gpt-image-2.5-flare", "gpt-image-2.5-sunburst", "gpt-image-2"] as const;
export type CodexImageModel = typeof CODEX_IMAGE_MODELS[number];
export type CodexImageQuality = "auto" | "low" | "medium" | "high";
export type CodexResponseVerbosity = "auto" | "low" | "medium" | "high";

export interface CodexApiConfig {
  fastMode: boolean;
  responseVerbosity: CodexResponseVerbosity;
  searchEnabled: boolean;
  imageEnabled: boolean;
  askEnabled: boolean;
  allowOtherProviders: boolean;
  searchMode: CodexSearchMode;
  searchContextSize: CodexSearchContextSize;
  imageModel: CodexImageModel;
  imageQuality: CodexImageQuality;
  usageStatus: boolean;
  /** Minutes between background status refreshes; 0 disables polling. */
  usagePollInterval: number;
  /** Tools a native Codex model does without, such as another web search. */
  hideToolsForCodexModels: string[];
}

export const CODEX_API_SETTINGS_NAMESPACE = "codex-api";

export const DEFAULT_CODEX_API_CONFIG: CodexApiConfig = {
  fastMode: false,
  responseVerbosity: "auto",
  searchEnabled: true,
  imageEnabled: true,
  askEnabled: false,
  allowOtherProviders: false,
  searchMode: "auto",
  searchContextSize: "medium",
  imageModel: "gpt-image-2.5-flare",
  imageQuality: "auto",
  usageStatus: true,
  usagePollInterval: 5,
  hideToolsForCodexModels: [],
};

function oneOf<T extends string>(value: unknown, values: readonly T[], fallback: T): T {
  return typeof value === "string" && values.includes(value as T) ? value as T : fallback;
}

export function normalizeCodexApiConfig(value: unknown): CodexApiConfig {
  if (!value || typeof value !== "object") return { ...DEFAULT_CODEX_API_CONFIG };
  const input = value as Record<string, unknown>;
  return {
    fastMode: typeof input.fastMode === "boolean"
      ? input.fastMode
      : DEFAULT_CODEX_API_CONFIG.fastMode,
    responseVerbosity: oneOf(
      input.responseVerbosity,
      ["auto", "low", "medium", "high"],
      DEFAULT_CODEX_API_CONFIG.responseVerbosity,
    ),
    searchEnabled: typeof input.searchEnabled === "boolean"
      ? input.searchEnabled
      : DEFAULT_CODEX_API_CONFIG.searchEnabled,
    imageEnabled: typeof input.imageEnabled === "boolean"
      ? input.imageEnabled
      : DEFAULT_CODEX_API_CONFIG.imageEnabled,
    askEnabled: typeof input.askEnabled === "boolean"
      ? input.askEnabled
      : DEFAULT_CODEX_API_CONFIG.askEnabled,
    allowOtherProviders: typeof input.allowOtherProviders === "boolean"
      ? input.allowOtherProviders
      : DEFAULT_CODEX_API_CONFIG.allowOtherProviders,
    searchMode: oneOf(
      input.searchMode,
      ["auto", "cached", "indexed", "live"],
      DEFAULT_CODEX_API_CONFIG.searchMode,
    ),
    searchContextSize: oneOf(
      input.searchContextSize,
      ["low", "medium", "high"],
      DEFAULT_CODEX_API_CONFIG.searchContextSize,
    ),
    imageModel: oneOf(input.imageModel, CODEX_IMAGE_MODELS, DEFAULT_CODEX_API_CONFIG.imageModel),
    imageQuality: oneOf(
      input.imageQuality,
      ["auto", "low", "medium", "high"],
      DEFAULT_CODEX_API_CONFIG.imageQuality,
    ),
    usageStatus: typeof input.usageStatus === "boolean"
      ? input.usageStatus
      : DEFAULT_CODEX_API_CONFIG.usageStatus,
    usagePollInterval: typeof input.usagePollInterval === "number"
        && Number.isFinite(input.usagePollInterval)
        && input.usagePollInterval >= 0
      ? Math.min(60, Math.round(input.usagePollInterval))
      : DEFAULT_CODEX_API_CONFIG.usagePollInterval,
    hideToolsForCodexModels: Array.isArray(input.hideToolsForCodexModels)
      ? [...new Set(input.hideToolsForCodexModels.filter(
        (name): name is string => typeof name === "string" && name.trim() !== "",
      ).map((name) => name.trim()))]
      : [...DEFAULT_CODEX_API_CONFIG.hideToolsForCodexModels],
  };
}

export function getCodexApiConfigPath(): string {
  return getSharedSettingsPath();
}

export function loadCodexApiConfig(path = getCodexApiConfigPath()): CodexApiConfig {
  return readSettingsNamespace(CODEX_API_SETTINGS_NAMESPACE, normalizeCodexApiConfig, path);
}

export function saveCodexApiConfig(
  config: CodexApiConfig,
  path = getCodexApiConfigPath(),
): void {
  writeSettingsNamespace(CODEX_API_SETTINGS_NAMESPACE, normalizeCodexApiConfig(config), path);
}
