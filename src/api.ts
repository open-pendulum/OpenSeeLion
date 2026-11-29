import { invoke } from "@tauri-apps/api/core";

export const buildTypes = ["Debug", "Release", "RelWithDebInfo", "MinSizeRel"] as const;
export type BuildType = typeof buildTypes[number];
export type Stage = "cmake" | "build" | "run";
export type Action = "load" | "refresh" | "reload" | "build" | "buildTarget" | "run";
export type ToolName = "cmake" | "ninja" | "cc" | "cxx" | "clangd" | "lldb";
export type ToolPaths = Record<ToolName, string>;

export interface Settings {
  buildType: BuildType;
  buildDir: string;
  cmakeArgs: string[];
  buildArgs: string[];
  autoConfigure: boolean;
  autoReload: boolean;
  tools: ToolPaths;
  runWorkingDir: string;
}

export interface Project {
  root: string;
  name: string;
  settings: Settings;
  detected: ToolPaths;
  buildDir: string;
  configured: boolean;
  targets: { name: string; artifact: string }[];
  selectedTarget: string | null;
  targetMissing: boolean;
  hasCmake: boolean;
  cmakeEnabled: boolean;
}

export interface TreeEntry {
  path: string;
  name: string;
  directory: boolean;
  generated: boolean;
}

export interface GitChange {
  path: string;
  status: string;
}

export type GitChangeAction = "stage" | "unstage" | "reset";

export interface GitSelection {
  path: string;
  mode: "working" | "staged" | "history";
  commit?: string;
}

export interface GitSides {
  left: string;
  right: string | null;
  editable: boolean;
  canStageHunks: boolean;
}

export interface GitHunk {
  indexText: string;
  workingText: string;
  indexRange: [number, number];
  workingRange: [number, number];
}

export interface GitCommit {
  id: string;
  author: string;
  date: string;
  summary: string;
}

export interface Attribution {
  line: number;
  author: string;
  time: number;
  summary: string;
  uncommitted: boolean;
}

export interface FileContents {
  path: string;
  contents: string;
  revision: string;
  readOnly: boolean;
}

export interface PreviewPosition {
  line: number;
  column: number;
  height?: number;
}

export interface Location extends PreviewPosition {
  path: string;
}

export interface SemanticToken extends PreviewPosition {
  kind: string;
  length: number;
  declaration: boolean;
  definition: boolean;
  virtual_method: boolean;
}

export type LanguageKind = "definition" | "declaration" | "implementation" | "references" | "semantic";
export type LanguageReply =
  | { kind: "locations"; items: Location[] }
  | { kind: "tokens"; items: SemanticToken[] };

export interface OperationEvent {
  root: string;
  stage: Stage;
  kind: "start" | "stdout" | "stderr" | "exit" | "finish" | "error";
  message: string;
  exitCode: number | null;
}

export interface TerminalEvent {
  root: string;
  id: number;
  bytes: number[];
  exited: boolean;
}

export type DebugControl = "continue" | "next" | "stepIn" | "stepOut" | "pause" | "disconnect";
export interface DebugSnapshot {
  status: "running" | "paused" | "ended";
  frame: { name: string; path: string | null; line: number; column: number } | null;
  variables: { name: string; value: string; type: string }[];
}

export interface DebugEvent {
  root: string;
  kind: string;
  body: { output?: string; category?: string; exitCode?: number } | null;
}

export const api = {
  version: () => invoke<string>("app_version"),
  projectActionsEnabled: (build: boolean, run: boolean) => invoke<void>("project_actions_enabled", { build, run }),
  launchPath: () => invoke<string | null>("launch_path"),
  access: (path: string) => invoke<{ root: string; trusted: boolean }>("project_access", { path }),
  openProject: (path: string, allow = false) => invoke<Project>("open_project", { path, allow }),
  createProject: (parent: string, name: string, language: "c" | "cpp") =>
    invoke<string>("create_project", { parent, name, language }),
  revealProject: (path: string) => invoke<void>("reveal_project", { path }),
  copyProjectPath: (path: string) => invoke<void>("copy_project_path", { path }),
  readProjectIcon: (path: string) => invoke<ArrayBuffer>("read_project_icon", { path }),
  closeProject: (root: string) => invoke<void>("close_project", { root }),
  enableCMake: (root: string) => invoke<Project>("enable_cmake", { root }),
  changedCMakeInputs: (root: string) => invoke<string | null>("changed_cmake_inputs", { root }),
  findFiles: (root: string, query: string) => invoke<string[]>("find_files", { root, query }),
  trashDirectory: (root: string, path: string) => invoke<void>("trash_directory", { root, path }),
  terminalOpen: (root: string, id: number, cols: number, rows: number) => invoke<void>("terminal_open", { root, id, cols, rows }),
  terminalWrite: (root: string, id: number, input: string) => invoke<void>("terminal_write", { root, id, input }),
  terminalResize: (root: string, id: number, cols: number, rows: number) => invoke<void>("terminal_resize", { root, id, cols, rows }),
  terminalClose: (root: string, id: number) => invoke<void>("terminal_close", { root, id }),
  debugStart: (root: string, breakpoints: Record<string, number[]>) => invoke<DebugSnapshot>("start_debug", { root, breakpoints }),
  debugState: (root: string) => invoke<DebugSnapshot>("debug_state", { root }),
  debugControl: (root: string, action: DebugControl) => invoke<void>("debug_control", { root, action }),
  debugBreakpoints: (root: string, path: string, lines: number[]) => invoke<void>("debug_breakpoints", { root, path, lines }),
  project: (root: string) => invoke<Project>("project_view", { root }),
  list: (root: string, path: string) => invoke<TreeEntry[]>("list_directory", { root, path }),
  gitBranch: (root: string) => invoke<string | null>("git_branch", { root }),
  gitChanges: (root: string) => invoke<GitChange[] | null>("git_changes", { root }),
  gitApplyChanges: (root: string, action: GitChangeAction, changes: GitChange[]) =>
    invoke<void>("git_apply_changes", { root, action, changes }),
  gitStageHunk: (root: string, path: string, hunk: GitHunk) => invoke<void>("git_stage_hunk", { root, path, hunk }),
  gitSides: (root: string, selection: GitSelection) => invoke<GitSides>("git_sides", { root, ...selection }),
  gitHistory: (root: string) => invoke<GitCommit[] | null>("git_history", { root }),
  gitCommitFiles: (root: string, commit: string) => invoke<string[]>("git_commit_files", { root, commit }),
  gitBlame: (root: string, path: string, contents: string) => invoke<Attribution[]>("git_blame", { root, path, contents }),
  read: (root: string, path: string) => invoke<FileContents>("read_file", { root, path }),
  save: (root: string, path: string, contents: string, revision: string) =>
    invoke<{ needsReload: boolean; revision: string }>("save_file", { root, path, contents, revision }),
  apply: (root: string, settings: Settings) => invoke<Project>("apply_settings", { root, settings }),
  select: (root: string, name: string) => invoke<Project>("select_target", { root, name }),
  perform: (root: string, action: Action) => invoke<Project>("perform", { root, action }),
  stop: (root: string) => invoke<void>("stop_run", { root }),
  stopConfigure: (root: string) => invoke<void>("stop_configure", { root }),
  language: (root: string, kind: LanguageKind, path: string, contents: string, position?: PreviewPosition) =>
    invoke<LanguageReply>("language_request", {
      root, query: { kind, path, contents, line: position?.line, column: position?.column },
    }),
};

export const basename = (path: string) => path.slice(path.lastIndexOf("/") + 1);
export const relative = (root: string, path: string) => path.startsWith(root + "/") ? path.slice(root.length + 1) : path;
export const isCpp = (path: string) => /\.(?:c|cc|cpp|cxx|h|hh|hpp|hxx|inl|ipp|tpp|ixx|cppm)$/i.test(path);
export const messageOf = (error: unknown) => error instanceof Error ? error.message : String(error);
