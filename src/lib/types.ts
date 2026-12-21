// Types mirroring the Rust backend (serde camelCase / snake_case enums).

export type Provider = "google" | "onedrive";

export type TaskStatus =
  | "downloading"
  | "queued"
  | "paused_manual"
  | "paused_priority"
  | "paused_network"
  | "paused_storage"
  | "paused_drive"
  | "completed"
  | "failed"
  | "cancelled";

export type FileStatus =
  | "queued"
  | "downloading"
  | "verifying"
  | "paused_manual"
  | "needs_permission"
  | "completed"
  | "failed"
  | "cancelled"
  | "skipped";

export interface FileView {
  id: number;
  taskId: number;
  name: string;
  remotePath: string;
  localPath: string;
  mimeType: string | null;
  size: number | null;
  downloaded: number;
  status: FileStatus;
  error: string | null;
  attempts: number;
  retryInMs: number | null;
  thumbnail: string | null;
}

export interface TaskView {
  id: number;
  code: string;
  name: string;
  provider: Provider;
  status: TaskStatus;
  error: string | null;
  destination: string;
  volumeLabel: string;
  createdAt: number;
  completedAt: number | null;
  totalBytes: number;
  downloadedBytes: number;
  sizeKnown: boolean;
  totalFiles: number;
  completedFiles: number;
  activeFiles: number;
  failedFiles: number;
  files: FileView[];
}

export type ThemeSetting = "light" | "dark" | "system";
export type DownloadMode = "sequential" | "parallel";

export interface Settings {
  theme: ThemeSetting;
  defaultDestination: string | null;
  mode: DownloadMode;
  maxTasks: number;
  maxFilesPerTask: number;
  maxTotalFiles: number;
  speedLimitKib: number;
  retryAttempts: number;
  autoResume: boolean;
  notifications: boolean;
  reserveMib: number;
  restoreQueue: boolean;
  showCompleted: boolean;
  globalPaused: boolean;
}

export interface NetworkState {
  online: boolean;
  google: boolean;
  onedrive: boolean;
  checked: boolean;
}

export type DriveKind =
  | "internal_ssd"
  | "internal_hdd"
  | "external_ssd"
  | "external_hdd"
  | "external"
  | "network"
  | "local";

export interface VolumeInfo {
  id: string;
  label: string;
  mountPoint: string;
  total: number;
  available: number;
  kind: DriveKind;
  kindLabel: string;
}

export interface Snapshot {
  tasks: TaskView[];
  settings: Settings;
  network: NetworkState;
  volumes: VolumeInfo[];
}

export interface RemoteItem {
  id: string;
  name: string;
  isFolder: boolean;
  mimeType: string | null;
  size: number | null;
  path: string[];
  parentId: string | null;
  thumbnail: string | null;
  downloadable: boolean;
  note: string | null;
  modified: string | null;
  childCount: number | null;
}

export interface Page {
  items: RemoteItem[];
  nextPageToken: string | null;
}

export interface LinkAnalysis {
  sessionId: string;
  provider: Provider;
  root: RemoteItem;
  page: Page | null;
  accountEmail: string | null;
}

export type ConflictPolicy = "rename" | "skip" | "replace";

export interface AddTaskRequest {
  sessionId: string;
  fileIds: string[];
  destination: string;
  conflictPolicy: ConflictPolicy;
  name: string | null;
}

export interface ConflictView {
  fileId: string;
  name: string;
  localPath: string;
}

export interface StorageProjection {
  available: number;
  queued: number;
  selected: number;
  reserve: number;
  remainingAfter: number;
  enough: boolean;
}

export interface StorageInfo {
  path: string;
  exists: boolean;
  volume: VolumeInfo | null;
  projection: StorageProjection | null;
}

export interface Account {
  id: string;
  provider: Provider;
  email: string;
  displayName: string | null;
  addedAt: number;
}

export interface CredentialStatus {
  google: boolean;
  googlePublicLinks: boolean;
  microsoft: boolean;
}

/** What the sign-in setup form shows (secrets are only reported as saved). */
export interface CredentialSetup {
  googleClientId: string | null;
  googleClientSecretSaved: boolean;
  googleApiKeySaved: boolean;
  microsoftClientId: string | null;
  microsoftTenant: string | null;
}

/** Omitted fields keep their saved value; an empty string removes it. */
export interface CredentialsInput {
  googleClientId?: string;
  googleClientSecret?: string;
  googleApiKey?: string;
  microsoftClientId?: string;
  microsoftTenant?: string;
}

export type HelpPage = "google-guide" | "google-console" | "microsoft-guide" | "microsoft-portal";

export interface AppError {
  code: string;
  message: string;
  provider?: Provider;
}

export type ToastLevel = "info" | "success" | "warning" | "error";

export interface ToastPayload {
  kind: string;
  level: ToastLevel;
  title: string;
  message: string;
}

export interface Toast extends ToastPayload {
  id: number;
}

export interface FileProgress {
  id: number;
  taskId: number;
  downloaded: number;
  total: number | null;
  speed: number;
  eta: number | null;
  verifying: boolean;
}

export interface TaskProgress {
  id: number;
  downloaded: number;
  total: number;
  sizeKnown: boolean;
  speed: number;
  eta: number | null;
  activeFiles: number;
  completedFiles: number;
}

export interface ProgressEvent {
  tasks: TaskProgress[];
  files: FileProgress[];
}
