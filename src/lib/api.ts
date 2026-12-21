// Typed wrappers around the Tauri commands defined in src-tauri/src/commands.rs.

import { invoke } from "@tauri-apps/api/core";

import type {
  Account,
  AddTaskRequest,
  AppError,
  ConflictView,
  CredentialSetup,
  CredentialStatus,
  CredentialsInput,
  HelpPage,
  LinkAnalysis,
  Page,
  Provider,
  RemoteItem,
  Settings,
  Snapshot,
  StorageInfo,
  TaskView,
  VolumeInfo,
} from "./types";

export const api = {
  snapshot: () => invoke<Snapshot>("get_snapshot"),
  analyseLink: (link: string) => invoke<LinkAnalysis>("analyse_link", { link }),
  listFolder: (sessionId: string, folderId: string, pageToken: string | null = null) =>
    invoke<Page>("list_folder", { sessionId, folderId, pageToken }),
  scanFolder: (sessionId: string, folderId: string) =>
    invoke<RemoteItem[]>("scan_folder", { sessionId, folderId }),
  checkConflicts: (sessionId: string, fileIds: string[], destination: string) =>
    invoke<ConflictView[]>("check_conflicts", { sessionId, fileIds, destination }),
  addTask: (request: AddTaskRequest) => invoke<TaskView>("add_task", { request }),
  storageInfo: (path: string, selectedBytes: number) =>
    invoke<StorageInfo>("storage_info", { path, selectedBytes: Math.max(0, Math.round(selectedBytes)) }),
  listVolumes: () => invoke<VolumeInfo[]>("list_volumes"),

  pauseTask: (taskId: number) => invoke<void>("pause_task", { taskId }),
  resumeTask: (taskId: number) => invoke<void>("resume_task", { taskId }),
  cancelTask: (taskId: number) => invoke<void>("cancel_task", { taskId }),
  renameTask: (taskId: number, name: string) => invoke<void>("rename_task", { taskId, name }),
  removeTask: (taskId: number) => invoke<void>("remove_task", { taskId }),
  moveTask: (taskId: number, toIndex: number) => invoke<void>("move_task", { taskId, toIndex }),

  pauseFile: (fileId: number) => invoke<void>("pause_file", { fileId }),
  resumeFile: (fileId: number) => invoke<void>("resume_file", { fileId }),
  cancelFile: (fileId: number) => invoke<void>("cancel_file", { fileId }),
  retryFile: (fileId: number) => invoke<void>("retry_file", { fileId }),
  approveRestart: (fileId: number) => invoke<void>("approve_restart", { fileId }),

  pauseAll: () => invoke<void>("pause_all"),
  resumeAll: () => invoke<void>("resume_all"),

  updateSettings: (settings: Settings) => invoke<Settings>("update_settings", { settings }),
  listAccounts: () => invoke<Account[]>("list_accounts"),
  credentialStatus: () => invoke<CredentialStatus>("credential_status"),
  credentialSetup: () => invoke<CredentialSetup>("credential_setup"),
  saveCredentials: (credentials: CredentialsInput) => invoke<CredentialStatus>("save_credentials", { credentials }),
  openHelp: (page: HelpPage) => invoke<void>("open_help", { page }),
  connectAccount: (provider: Provider) => invoke<Account>("connect_account", { provider }),
  disconnectAccount: (accountId: string) => invoke<void>("disconnect_account", { accountId }),
  reveal: (taskId: number, fileId: number | null = null) => invoke<void>("reveal", { taskId, fileId }),
};

export function isAppError(e: unknown): e is AppError {
  return typeof e === "object" && e !== null && "code" in e && "message" in e;
}

/** Plain-language message for any error thrown by a command. */
export function errorMessage(e: unknown): string {
  if (isAppError(e)) return e.message;
  if (typeof e === "string") return e;
  if (e instanceof Error) return e.message;
  return "Something went wrong. Please try again.";
}
