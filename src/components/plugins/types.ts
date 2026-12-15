export interface NativeService {
  entry: string;
  version: string;
  sha256: string;
  protocolVersion: number;
  lifecycle: 'onDemand' | 'background';
}

export interface PluginAuxiliaryWindow {
  entry: string;
  presentation: 'bottomPanel' | 'centeredDialog' | 'fullscreenOverlay' | 'floatingPin';
  instancePolicy?: 'single' | 'multiple';
}

export interface InspectedPluginPackage {
  appId: string;
  name: string;
  version: string;
  publisherId: string;
  publisherName: string;
  publisherKeyId: string;
  targetOs: string;
  targetArch: string;
  hostApiMin: string;
  hostApiMax: string;
  entry: string;
  windows: Record<string, PluginAuxiliaryWindow>;
  permissions: string[];
  nativeService?: NativeService | null;
  files: Record<string, string>;
}

export interface InstalledPlugin {
  appId: string;
  name: string;
  version: string;
  publisherId: string;
  publisherName: string;
  publisherKeyId: string;
  entry: string;
  windows: Record<string, PluginAuxiliaryWindow>;
  permissions: string[];
  nativeService?: NativeService | null;
  enabled: boolean;
  installedAt: string;
}

export interface NativeServiceStatus {
  appId: string;
  state: 'connecting' | 'connected' | 'recovering' | 'unavailable' | 'disconnected';
  errorCode: string | null;
  message: string | null;
  correlationId: string | null;
  updatedAt: number;
}

export type CatalogTargetOs = 'macos' | 'windows' | 'linux';
export type CatalogTargetArch = 'aarch64' | 'x86_64';

export interface CatalogTarget {
  os: CatalogTargetOs;
  arch: CatalogTargetArch;
  url: string;
  fileName: string;
  size: number;
  sha256: string;
}

export interface CatalogApp {
  appId: string;
  name: string;
  description: string;
  publisherId: string;
  publisherName: string;
  icon: string;
  latestVersion: string;
  publishedAt: string;
  notes: string;
  publisherKeyId: string;
  hostApiMin: string;
  hostApiMax: string;
  permissions: string[];
  target: CatalogTarget | null;
}

export interface CatalogSnapshot {
  rootSequence: number;
  catalogSequence: number;
  generatedAt: string;
  expiresAt: string;
  expired: boolean;
  apps: CatalogApp[];
}

export interface ManagedCatalogApp extends CatalogApp {
  installedVersion: string | null;
  enabled: boolean | null;
  installedAt: string | null;
  remoteActionsAllowed: boolean;
  updateAvailable: boolean;
  addedPermissions: string[];
  removedPermissions: string[];
}

export interface PluginCommandError {
  code: string;
  message: string;
  correlationId: string;
}

export interface PluginHistoryRecord {
  id: number;
  appId: string;
  action: 'install' | 'update' | 'rollback' | 'enable' | 'disable' | 'uninstall';
  version: string;
  occurredAt: string;
  result: 'success' | 'failed' | 'rolled-back';
  errorCode: string | null;
  operationId: string | null;
  correlationId: string | null;
  steps: string[];
  finalAvailableVersion: string | null;
}

export type PluginOperationStage =
  | 'download'
  | 'verify'
  | 'staging'
  | 'health-check'
  | 'activate'
  | 'complete'
  | 'rolled-back'
  | 'error';

export interface PluginOperationSnapshot {
  operationId: string;
  correlationId: string;
  appId: string;
  name: string;
  version: string;
  publisherId: string;
  publisherName: string;
  publisherKeyId: string;
  entry: string | null;
  windows: Record<string, PluginAuxiliaryWindow>;
  permissions: string[];
  nativeService: NativeService | null;
  stage: PluginOperationStage;
  steps: PluginOperationStage[];
  downloadedBytes: number;
  totalBytes: number;
  errorCode: string | null;
  message: string | null;
  finalAvailableVersion: string | null;
}

export interface CatalogInstallResult {
  operation: PluginOperationSnapshot;
  installed: InstalledPlugin;
}

export type CatalogDownloadMode = 'auto' | 'accelerator' | 'direct';

export interface CatalogDownloadSettings {
  mode: CatalogDownloadMode;
  acceleratorUrl: string;
}

export interface DevelopmentPreview {
  token: string;
  digest: string;
  package: InspectedPluginPackage;
}

export type DropPreview =
  | { kind: 'official'; ticket: string; package: InspectedPluginPackage }
  | { kind: 'development'; preview: DevelopmentPreview };

export interface PluginApi {
  previewDrop(file: File, onRead: (received: number) => void): Promise<DropPreview>;
  cancelDrop(id: string): Promise<void>;
  developerMode(): Promise<boolean>;
  setDeveloperMode(enabled: boolean): Promise<void>;
  previewDevelopment(path: string): Promise<DevelopmentPreview>;
  finishDevelopment(token: string, accept: boolean): Promise<InstalledPlugin | null>;
  stopDevelopment(appId: string, uninstall: boolean): Promise<void>;
  inspectPackage(path: string): Promise<InspectedPluginPackage>;
  installPackage(path: string): Promise<InstalledPlugin>;
  listInstalled(): Promise<InstalledPlugin[]>;
  listNativeServiceStatuses(): Promise<NativeServiceStatus[]>;
  listenNativeServiceStatuses(listener: (status: NativeServiceStatus) => void): Promise<() => void>;
  listHistory(): Promise<PluginHistoryRecord[]>;
  listCatalog(): Promise<CatalogSnapshot | null>;
  refreshCatalog(): Promise<CatalogSnapshot>;
  getCatalogDownloadSettings(): Promise<CatalogDownloadSettings>;
  updateCatalogDownloadSettings(settings: CatalogDownloadSettings): Promise<CatalogDownloadSettings>;
  installCatalogApp(appId: string, acceptedPermissions: string[]): Promise<PluginOperationSnapshot>;
  updateCatalogApp(appId: string, acceptedAddedPermissions: string[]): Promise<PluginOperationSnapshot>;
  completeCatalogInstall(operationId: string): Promise<CatalogInstallResult>;
  failCatalogInstall(operationId: string): Promise<PluginOperationSnapshot>;
  cancelCatalogInstall(operationId: string): Promise<PluginOperationSnapshot>;
  getOperation(operationId: string): Promise<PluginOperationSnapshot>;
  getLatestOperation(): Promise<PluginOperationSnapshot | null>;
  getLatestOperations(): Promise<PluginOperationSnapshot[]>;
  listenOperations(listener: (operation: PluginOperationSnapshot) => void): Promise<() => void>;
  confirmPluginLaunch(appId: string, version: string): Promise<boolean>;
  rollbackPluginLaunch(appId: string, version: string): Promise<InstalledPlugin | null>;
  setEnabled(appId: string, enabled: boolean): Promise<void>;
  uninstall(appId: string, deleteData: boolean): Promise<void>;
}
