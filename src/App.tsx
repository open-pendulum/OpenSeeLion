import { Fragment, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { open } from "@tauri-apps/plugin-dialog";
import { readAppearance, saveAppearance, type Appearance } from "./appearance";
import {
  api, basename, buildTypes, isCpp, messageOf, relative,
  type Action, type Attribution, type BuildType, type DebugControl, type DebugEvent, type DebugSnapshot,
  type FileContents, type GitChange, type GitChangeAction, type GitHunk, type GitSelection,
  type LanguageKind, type Location, type OperationEvent, type PreviewPosition, type Project,
  type Settings, type Stage,
} from "./api";
import { Editor, type EditorHandle } from "./Editor";
import { Icon } from "./Icon";
import { Search } from "./Search";
import { TerminalPane } from "./TerminalPane";
import { ChangesPane, GitComparison, GitHistoryPane, gitSelectionKey } from "./GitPane";
import { ProjectMenu, readRecentProjects, saveRecentProjects, type RecentProject } from "./ProjectMenu";
import { Welcome } from "./Welcome";
import { FullscreenWindowControls } from "./FullscreenWindowControls";
import { Dock, FileMark, ProjectTree, SettingsForm, type DockTab, type StageLog } from "./panels";

interface Buffer extends FileContents {
  root: string;
  saved: string;
  position: PreviewPosition;
  scrollTop: number;
  editorVersion: number;
  timer?: number;
  saving?: Promise<void>;
  saveError?: string;
  composing?: boolean;
}

const beginning = { line: 0, column: 0 };
const noBreakpoints: number[] = [];
const emptyShortcuts = [
  ["随处搜索", "双击 Shift"],
  ["转到文件", "⇧⌘O"],
  ["最近的文件", "⌘E"],
] as const;
const outputTools = [["run", "Run"], ["build", "Build"], ["cmake", "CMake"]] as const;
const projectActionDefinitions = {
  build: { id: "project-build", label: "Build Project", detail: "⌘F9" },
  buildTarget: { id: "project-build-target", label: "Build Target" },
  run: { id: "project-run", label: "Run Target", detail: "⌃R" },
} as const;
type ProjectAction = keyof typeof projectActionDefinitions;
type ProjectActionId = (typeof projectActionDefinitions)[ProjectAction]["id"];
const emptyLogs = (): Record<Stage, StageLog> => ({
  cmake: { text: "", status: "idle" },
  build: { text: "", status: "idle" },
  run: { text: "", status: "idle" },
});

export function App() {
  const [recentProjects, setRecentProjects] = useState(readRecentProjects);
  const [projects, setProjects] = useState<Project[]>([]);
  const [activeRoot, setActiveRoot] = useState("");
  const [activeFiles, setActiveFiles] = useState<Record<string, string>>({});
  const [pendingTrust, setPendingTrust] = useState("");
  const [opening, setOpening] = useState(false);
  const [problem, setProblem] = useState("");
  const [version, setVersion] = useState("");
  const [appearance, setAppearance] = useState(readAppearance);
  const [preview, setPreview] = useState<Appearance | null>(null);
  const effectiveAppearance = preview ?? appearance;
  const [systemDark, setSystemDark] = useState(() => matchMedia("(prefers-color-scheme: dark)").matches);
  const light = effectiveAppearance.theme === "Daylight" || (effectiveAppearance.theme === "System" && !systemDark);
  const flushes = useRef(new Map<string, () => Promise<void>>());
  const picking = useRef(false);

  useEffect(() => { saveRecentProjects(recentProjects); }, [recentProjects]);
  useEffect(() => {
    if (!activeRoot) void api.projectActionsEnabled(false, false).catch(() => {});
  }, [activeRoot]);
  useEffect(() => {
    void api.version().then(setVersion).catch(() => {});
    const media = matchMedia("(prefers-color-scheme: dark)");
    const update = () => setSystemDark(media.matches);
    media.addEventListener("change", update);
    return () => media.removeEventListener("change", update);
  }, []);
  useEffect(() => {
    const root = document.documentElement;
    root.dataset.theme = light ? "light" : "dark";
    root.style.setProperty("--mono", `"${effectiveAppearance.font}", monospace`);
    root.style.setProperty("--editor-font-size", `${effectiveAppearance.size}px`);
    root.style.setProperty("--editor-spacing", String(effectiveAppearance.spacing));
    requestAnimationFrame(() => window.dispatchEvent(new Event("resize")));
  }, [effectiveAppearance, light]);

  function applyAppearance(value: Appearance) {
    saveAppearance(value);
    setAppearance(value);
    setPreview(null);
  }

  async function enter(path: string, allow = false) {
    setOpening(true);
    setProblem("");
    try {
      const access = await api.access(path);
      if (!allow && !access.trusted) {
        setPendingTrust(access.root);
        return;
      }
      let opened = await api.openProject(access.root, allow);
      if (!opened.cmakeEnabled && opened.hasCmake && basename(path) === "CMakeLists.txt") {
        opened = await api.enableCMake(opened.root);
      }
      setPendingTrust("");
      setProjects((old) => old.some(({ root }) => root === opened.root)
        ? old.map((item) => item.root === opened.root && !item.cmakeEnabled && opened.cmakeEnabled ? opened : item)
        : [...old, opened]);
      setActiveRoot(opened.root);
      const entry = { root: opened.root, name: opened.name };
      setRecentProjects((old) => [
        { ...old.find(({ root }) => root === entry.root), ...entry },
        ...old.filter(({ root }) => root !== entry.root),
      ].slice(0, 8));
    } catch (error) {
      setProblem(messageOf(error));
    } finally {
      setOpening(false);
    }
  }

  async function choose(cmakeFile = false) {
    if (picking.current) return;
    picking.current = true;
    try {
      const path = await open({
        directory: !cmakeFile, multiple: false,
        title: cmakeFile ? "Select CMakeLists.txt" : "Open project",
        ...(cmakeFile ? { filters: [{ name: "CMakeLists.txt", extensions: ["txt"] }] } : {}),
      });
      if (typeof path === "string") await enter(path);
    } catch (error) {
      setProblem(messageOf(error));
    } finally {
      picking.current = false;
    }
  }

  async function closeProject(root: string) {
    try {
      await flushes.current.get(root)?.();
      await api.closeProject(root);
      setProjects((old) => old.filter((project) => project.root !== root));
      setActiveRoot((current) => current === root ? projects.find((project) => project.root !== root)?.root ?? "" : current);
    } catch (error) {
      setProblem(messageOf(error));
    }
  }

  useEffect(() => {
    let closing = false;
    let disposed = false;
    const appWindow = getCurrentWindow();
    const close = appWindow.onCloseRequested(async (event) => {
      event.preventDefault();
      if (closing) return;
      closing = true;
      try {
        await Promise.all([...flushes.current.values()].map((flush) => flush()));
        await appWindow.destroy();
      } catch (error) {
        closing = false;
        setProblem(messageOf(error));
      }
    });
    void api.launchPath().then((path) => {
      if (path && !disposed) void enter(path);
    }).catch((error: unknown) => setProblem(messageOf(error)));
    return () => { disposed = true; void close.then((stop) => stop()); };
  }, []);

  return <>
    <FullscreenWindowControls report={setProblem} />
    {projects.map((project) => <Workbench key={project.root} initial={project} visible={project.root === activeRoot}
      recent={recentProjects} projects={projects} activeFiles={activeFiles} switchProject={setActiveRoot}
      version={version} appearance={appearance} effectiveAppearance={effectiveAppearance} light={light}
      previewAppearance={setPreview} applyAppearance={applyAppearance}
      openRecent={enter} choose={choose} closeProject={() => void closeProject(project.root)}
      register={(flush) => {
        if (flush) flushes.current.set(project.root, flush);
        else flushes.current.delete(project.root);
      }}
      onFile={(path) => setActiveFiles((old) => ({ ...old, [project.root]: path ? basename(path) : "" }))} />)}
    {projects.length === 0 && <Welcome version={version} projects={recentProjects} busy={opening}
      choose={choose} enter={enter} report={setProblem}
      edit={(root, change) => setRecentProjects((old) => old.map((project) => project.root === root ? { ...project, ...change } : project))}
      remove={(root) => setRecentProjects((old) => old.filter((project) => project.root !== root))} />}
    {pendingTrust && <div className="modal-backdrop"><section className="trust-dialog" role="alertdialog" aria-modal="true" aria-labelledby="trust-title">
      <h2 id="trust-title">Trust this project?</h2>
      <p>{pendingTrust}</p><p>CMake, Git and terminal operations may execute code from this project.</p>
      <footer><button autoFocus onClick={() => setPendingTrust("")}>Cancel</button>
        <button className="primary" disabled={opening} onClick={() => void enter(pendingTrust, true)}>Trust and Open</button></footer>
    </section></div>}
    {problem && <div className="notice error app-error" role="alert">{problem}<button onClick={() => setProblem("")}>Dismiss</button></div>}
  </>;
}

function Workbench({ initial, visible, recent, projects, activeFiles, switchProject, openRecent, choose, closeProject, register, onFile,
  version, appearance, effectiveAppearance, light, previewAppearance, applyAppearance }: {
  initial: Project; visible: boolean; recent: RecentProject[]; projects: Project[]; activeFiles: Record<string, string>;
  switchProject: (root: string) => void; openRecent: (path: string) => Promise<void>; choose: (cmakeFile?: boolean) => Promise<void>;
  closeProject: () => void; register: (flush: (() => Promise<void>) | null) => void; onFile: (path: string | null) => void;
  version: string; appearance: Appearance; effectiveAppearance: Appearance; light: boolean;
  previewAppearance: (value: Appearance | null) => void; applyAppearance: (value: Appearance) => void;
}) {
  const [project, setProject] = useState(initial);
  const [gitBranch, setGitBranch] = useState<string | null>(null);
  const [sidePanel, setSidePanel] = useState<"project" | "changes">("project");
  const [comparison, setComparison] = useState<GitSelection | null>(null);
  const [diffFiles, setDiffFiles] = useState<GitSelection[]>([]);
  const [diffEdge, setDiffEdge] = useState<"first" | "last">();
  const diffPath = comparison?.path ?? null;
  const [gitRevision, refreshGit] = useState(0);
  const [tabs, setTabs] = useState<string[]>([]);
  const [active, setActive] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [pendingBuildType, setPendingBuildType] = useState<BuildType | null>(null);
  const [phase, setPhase] = useState<Stage | null>(null);
  const [logs, setLogs] = useState(emptyLogs);
  const [dock, setDock] = useState<DockTab | "terminal" | "debug" | "git" | null>(null);
  const [terminalOpened, setTerminalOpened] = useState(false);
  const [references, setReferences] = useState<Location[] | null>(null);
  const [needsReload, setNeedsReload] = useState(false);
  const [showSettings, setShowSettings] = useState(false);
  const [searchMode, setSearchMode] = useState<"all" | "files" | null>(null);
  const [targetWarning, setTargetWarning] = useState("");
  const [trashPath, setTrashPath] = useState("");
  const [trashing, setTrashing] = useState(false);
  const [trashError, setTrashError] = useState("");
  const [attribution, setAttribution] = useState<Attribution[]>([]);
  const [debug, setDebug] = useState<DebugSnapshot | null>(null);
  const [breakpoints, setBreakpoints] = useState<Record<string, number[]>>(() => {
    try { return JSON.parse(localStorage.getItem(`openseelion.breakpoints:${initial.root}`) ?? "{}"); }
    catch { return {}; }
  });
  const [problem, setProblem] = useState("");
  const [notice, setNotice] = useState("");
  const [treeRevision, refreshTree] = useState(0);
  const [modelRevision, refreshModel] = useState(0);
  const [cursor, setCursor] = useState(beginning);
  const [languageStatus, setLanguageStatus] = useState("");
  const [, redraw] = useState(0);

  const current = useRef(initial);
  const activePath = useRef<string | null>(null);
  const buffers = useRef(new Map<string, Buffer>());
  const navigation = useRef<{ back: Location[]; forward: Location[] }>({ back: [], forward: [] });
  const recentFiles = useRef<string[]>([]);
  const shift = useRef({ pressed: false, time: 0 });
  const documentRequest = useRef(0);
  const cmakeEdits = useRef(0);
  const reloadingInputs = useRef<string | null>(null);
  const operation = useRef(false);
  const invokeProjectAction = useRef<(id: ProjectActionId) => void>(() => {});
  const keepTerminal = useRef(false);
  const editor = useRef<EditorHandle>(null);
  const buffer = active ? buffers.current.get(active) : undefined;
  const diffBuffer = comparison?.mode === "working" ? buffers.current.get(project.root + "/" + comparison.path) : undefined;
  const diffIndex = comparison ? diffFiles.findIndex((file) => gitSelectionKey(file) === gitSelectionKey(comparison)) : -1;

  useEffect(() => {
    const root = project?.root;
    if (!root) return;
    let cancelled = false;
    let request = 0;
    function refresh() {
      if (!root) return;
      const sequence = ++request;
      void api.gitBranch(root).then((branch) => {
        if (!cancelled && sequence === request) setGitBranch(branch);
      }).catch(() => {});
    }
    refresh();
    const onFocus = () => { refresh(); refreshGit((version) => version + 1); };
    window.addEventListener("focus", onFocus);
    return () => {
      cancelled = true;
      window.removeEventListener("focus", onFocus);
    };
  }, [project?.root]);

  function publish(view: Project) {
    current.current = view;
    setProject(view);
  }

  function focus(path: string | null) {
    const previous = activePath.current && buffers.current.get(activePath.current);
    if (previous && previous.path !== path && !previous.composing) void saveBuffer(previous).catch(() => {});
    setComparison(null);
    activePath.current = path;
    setActive(path);
    onFile(path);
    if (path) recentFiles.current = [path, ...recentFiles.current.filter((entry) => entry !== path)].slice(0, 25);
    setCursor((path && buffers.current.get(path)?.position) || beginning);
  }

  function renderBuffers() {
    redraw((version) => version + 1);
  }

  function saveBuffer(file: Buffer): Promise<void> {
    if (file.composing) return Promise.reject(new Error("Finish composing text before saving this file."));
    window.clearTimeout(file.timer);
    file.timer = undefined;
    if (file.saving) return file.saving;
    if (file.contents === file.saved) return Promise.resolve();
    file.saving = (async () => {
      try {
        while (!file.composing && file.contents !== file.saved) {
          const contents = file.contents;
          const saved = await api.save(file.root, file.path, contents, file.revision);
          file.saved = contents;
          file.revision = saved.revision;
          if (saved.needsReload && current.current?.root === file.root) {
            cmakeEdits.current += 1;
            setNeedsReload(true);
          }
        }
        file.saveError = undefined;
        if (current.current?.root === file.root) refreshGit((version) => version + 1);
      } catch (error) {
        file.saveError = messageOf(error);
        throw new Error(file.saveError);
      } finally {
        file.saving = undefined;
        renderBuffers();
      }
    })();
    return file.saving;
  }

  async function flush() {
    const results = await Promise.allSettled(Array.from(buffers.current.values(), saveBuffer));
    const failed = results.find((result) => result.status === "rejected");
    if (failed?.status === "rejected") throw failed.reason;
  }

  function changed(file: Buffer, contents: string) {
    file.contents = contents;
    window.clearTimeout(file.timer);
    if (!file.composing) file.timer = window.setTimeout(() => { void saveBuffer(file).catch(() => {}); }, 280);
    renderBuffers();
  }

  function compose(file: Buffer, composing: boolean) {
    file.composing = composing;
    if (composing) window.clearTimeout(file.timer);
    else changed(file, file.contents);
  }

  function updatePosition(file: Buffer, position: PreviewPosition, scrollTop: number) {
    file.position = position;
    file.scrollTop = scrollTop;
    if (activePath.current === file.path) {
      setCursor((old) => old.line === position.line && old.column === position.column ? old : position);
    }
  }

  async function task(work: () => Promise<void>) {
    if (operation.current) return;
    operation.current = true;
    keepTerminal.current = false;
    setBusy(true);
    setProblem("");
    setNotice("");
    try {
      await work();
    } catch (error) {
      setProblem(messageOf(error));
    } finally {
      operation.current = false;
      setBusy(false);
      setPhase(null);
    }
  }

  async function operate(view: Project, action: Action) {
    const edits = cmakeEdits.current;
    try {
      publish(await api.perform(view.root, action));
      if (cmakeEdits.current === edits) setNeedsReload(false);
    } catch (error) {
      const fresh = await api.project(view.root).catch(() => null);
      if (fresh) publish(fresh);
      if (fresh?.targetMissing && ["run", "buildTarget"].includes(action)) {
        setTargetWarning(fresh.selectedTarget ?? "");
        return;
      }
      throw error;
    } finally {
      refreshTree((version) => version + 1);
      refreshModel((version) => version + 1);
    }
  }

  function perform(action: Action) {
    const view = current.current;
    if (!view) return;
    if (view.targetMissing && ["run", "buildTarget"].includes(action)) {
      setTargetWarning(view.selectedTarget ?? "");
      return;
    }
    void task(async () => {
      if (action === "reload") {
        setDock("cmake");
        reloadingInputs.current = await api.changedCMakeInputs(view.root);
      }
      await flush();
      await operate(view, action);
    });
  }

  function apply(settings: Settings) {
    const view = current.current;
    if (!view) return;
    void task(async () => {
      setPendingBuildType(settings.buildType);
      try {
        await flush();
        publish(await api.apply(view.root, settings));
        setShowSettings(false);
        refreshTree((version) => version + 1);
        refreshModel((version) => version + 1);
      } finally {
        setPendingBuildType(null);
      }
    });
  }

  function selectTarget(name: string) {
    const view = current.current;
    if (!view) return;
    void task(async () => publish(await api.select(view.root, name)));
  }

  function handleOperation(event: OperationEvent) {
    if (event.root !== current.current?.root) return;
    const { stage, kind } = event;
    if (kind === "start") {
      setPhase(stage);
      setDock(keepTerminal.current ? "terminal" : stage);
      setLogs((old) => ({ ...old, [stage]: { text: "", status: "active" } }));
      return;
    }
    if (kind === "error") setDock(keepTerminal.current ? "terminal" : stage);
    setLogs((old) => {
      const previous = old[stage];
      if (kind === "finish") {
        if (previous.status === "failed") return old;
        return { ...old, [stage]: { ...previous, status: "done" } };
      }
      const exitCode = kind === "exit" ? event.exitCode : null;
      const message = exitCode === null ? event.message : `Exit code ${exitCode}`;
      const failed = kind === "error" || (stage === "run" && exitCode !== null && exitCode !== 0);
      return { ...old, [stage]: { status: failed ? "failed" : previous.status, text: previous.text + message + "\n" } };
    });
  }

  useEffect(() => {
    const events = listen<OperationEvent>("operation", (event) => handleOperation(event.payload));
    const debugEvents = listen<DebugEvent>("debug-event", ({ payload }) => {
      if (payload.root !== initial.root) return;
      if (payload.kind === "output" && payload.body?.category !== "telemetry" && payload.body?.output) {
        setLogs((old) => ({ ...old, run: { ...old.run, text: old.run.text + payload.body?.output } }));
      } else if (payload.kind === "stopped") {
        void api.debugState(initial.root).then(publishDebug).catch(() => {});
      } else if (payload.kind === "continued") {
        setDebug({ status: "running", frame: null, variables: [] });
      } else if (payload.kind === "terminated" || payload.kind === "exited") {
        setDebug({ status: "ended", frame: null, variables: [] });
        if (payload.body?.exitCode != null) {
          setLogs((old) => ({ ...old, run: { ...old.run, text: old.run.text + `Exit code ${payload.body?.exitCode}\n` } }));
        }
      }
    });
    register(flush);
    void events.then(() => task(() => operate(initial, "load"))).catch((error: unknown) => setProblem(messageOf(error)));
    return () => { register(null); void events.then((stop) => stop()); void debugEvents.then((stop) => stop()); };
  }, []);

  useEffect(() => {
    if (!visible) return;
    const listener = listen("app-settings", () => { setProblem(""); setShowSettings(true); });
    const projectMenu = listen<ProjectActionId>("project-action", ({ payload }) => invokeProjectAction.current(payload));
    return () => { void listener.then((stop) => stop()); void projectMenu.then((stop) => stop()); };
  }, [visible]);

  useEffect(() => {
    if (initial.cmakeEnabled && !current.current.cmakeEnabled) {
      publish(initial);
      perform("load");
    }
  }, [initial]);

  useEffect(() => {
    if (!visible || (!buffer && !diffBuffer)) return;
    const file = diffBuffer ?? buffer;
    if (!file) return;
    let disposed = false;
    let pending = false;
    async function checkDisk() {
      if (!file || pending || file.composing || file.saving || file.contents !== file.saved) return;
      const revision = file.revision;
      pending = true;
      try {
        const disk = await api.read(file.root, file.path);
        if (!disposed && disk.revision !== revision && file.revision === revision &&
            !file.composing && !file.saving && file.contents === file.saved) {
          Object.assign(file, disk, { saved: disk.contents, saveError: undefined, editorVersion: file.editorVersion + 1 });
          renderBuffers();
        }
      } catch { /* Removed files remain open so they can still be read. */ }
      finally { pending = false; }
    }
    const timer = window.setInterval(checkDisk, 2_000);
    window.addEventListener("focus", checkDisk);
    return () => { disposed = true; window.clearInterval(timer); window.removeEventListener("focus", checkDisk); };
  }, [visible, buffer, diffBuffer]);

  useEffect(() => {
    if (!visible) return;
    const drop = getCurrentWebview().onDragDropEvent(({ payload }) => {
      if (payload.type !== "drop" || !current.current) return;
      const { x, y } = payload.position;
      const destination = document.elementFromPoint(x / window.devicePixelRatio, y / window.devicePixelRatio);
      if (!destination?.closest(".editor-empty")) return;
      const [path] = payload.paths;
      if (path) showFile(path);
    });
    return () => { void drop.then((stop) => stop()); };
  }, [visible]);

  useEffect(() => {
    let disposed = false;
    let polling = false;
    const timer = window.setInterval(async () => {
      if (disposed || operation.current || polling) return;
      const view = current.current;
      polling = true;
      try {
        if (!view.cmakeEnabled) {
          const latest = await api.project(view.root);
          if (!disposed && latest.hasCmake !== view.hasCmake) publish(latest);
          return;
        }
        const changed = await api.changedCMakeInputs(view.root);
        if (disposed || operation.current) return;
        if (changed) setNeedsReload(true);
        else if (reloadingInputs.current) setNeedsReload(false);
        const previous = reloadingInputs.current;
        reloadingInputs.current = changed;
        if (changed && view.settings.autoReload && changed !== previous) {
          perform("refresh");
        }
      } catch { /* Closing a project can race with a poll. */ }
      finally { polling = false; }
    }, 850);
    return () => { disposed = true; window.clearInterval(timer); };
  }, [project.root, project.settings.autoReload]);

  async function openDocument(path: string, target?: PreviewPosition) {
    const view = current.current;
    if (!view) return;
    const request = ++documentRequest.current;
    setNotice("");
    let file = buffers.current.get(path);
    if (!file) {
      const data = await api.read(view.root, path);
      if (request !== documentRequest.current || view.root !== current.current?.root) return;
      file = buffers.current.get(data.path);
      if (!file) {
        file = { ...data, root: view.root, saved: data.contents, position: beginning, scrollTop: 0, editorVersion: 0 };
        buffers.current.set(file.path, file);
        const newPath = file.path;
        setTabs((old) => [...old, newPath]);
      }
    }
    if (target) {
      file.position = target;
      file.scrollTop = 0;
    }
    const document = file;
    focus(document.path);
    if (target) {
      requestAnimationFrame(() => {
        if (activePath.current === document.path) editor.current?.navigate(target);
      });
    }
  }

  function showFile(path: string) {
    void openDocument(path).catch((error: unknown) => setProblem(messageOf(error)));
  }

  useEffect(() => {
    setAttribution([]);
    if (!visible || !gitBranch || !buffer || !buffer.path.startsWith(project.root + "/")) return;
    let stale = false;
    const timer = window.setTimeout(() => {
      void api.gitBlame(project.root, relative(project.root, buffer.path), buffer.contents)
        .then((items) => { if (!stale) setAttribution(items); }).catch(() => {});
    }, 390);
    return () => { stale = true; window.clearTimeout(timer); };
  }, [active, buffer?.contents, project.root, gitBranch, visible, gitRevision]);

  useEffect(() => {
    try { localStorage.setItem(`openseelion.breakpoints:${project.root}`, JSON.stringify(breakpoints)); }
    catch { /* Breakpoints still work for the current session. */ }
  }, [breakpoints, project.root]);

  function toggleBreakpoint(path: string, line: number) {
    const lines = breakpoints[path] ?? [];
    const next = lines.includes(line) ? lines.filter((value) => value !== line) : [...lines, line].sort((a, b) => a - b);
    setBreakpoints((old) => ({ ...old, [path]: next }));
    if (debug && debug.status !== "ended") {
      void api.debugBreakpoints(project.root, path, next).catch((error: unknown) => setProblem(messageOf(error)));
    }
  }

  function publishDebug(state: DebugSnapshot) {
    setDebug(state);
    if (state.status !== "paused") return;
    setDock((previous) => previous === "terminal" ? previous : "debug");
    const frame = state.frame;
    if (frame?.path?.startsWith(initial.root + "/")) jump({ ...frame, path: frame.path });
  }

  function startDebug() {
    if (project.targetMissing) {
      setTargetWarning(project.selectedTarget ?? "");
      return;
    }
    void task(async () => {
      setDock("run");
      await flush();
      try {
        publishDebug(await api.debugStart(project.root, breakpoints));
      } catch (error) {
        const fresh = await api.project(project.root).catch(() => null);
        if (fresh) publish(fresh);
        if (fresh?.targetMissing) setTargetWarning(fresh.selectedTarget ?? "");
        else throw error;
      }
    });
  }

  function debugAction(action: DebugControl) {
    void api.debugControl(project.root, action).then(() => {
      if (action === "disconnect") setDebug({ status: "ended", frame: null, variables: [] });
    }).catch((error: unknown) => setProblem(messageOf(error)));
  }

  function compare(selection: GitSelection, files: GitSelection[] = diffFiles, edge?: "first" | "last") {
    setDiffFiles(files);
    setDiffEdge(edge);
    setComparison(selection);
    if (selection.mode !== "working") return;
    const path = project.root + "/" + selection.path;
    if (buffers.current.has(path)) return;
    void api.read(project.root, path).then((data) => {
      if (buffers.current.has(data.path)) return;
      buffers.current.set(data.path, { ...data, root: project.root, saved: data.contents, position: beginning, scrollTop: 0, editorVersion: 0 });
      setTabs((old) => [...old, data.path]);
    }).catch(() => { /* Deleted or binary files are displayed as read-only comparisons. */ });
  }

  async function closeTab(path: string) {
    const file = buffers.current.get(path);
    if (!file) return;
    try {
      await saveBuffer(file);
      const openFiles = [...buffers.current.keys()];
      buffers.current.delete(path);
      const remaining = [...buffers.current.keys()];
      setTabs(remaining);
      if (activePath.current === path) focus(remaining[Math.max(0, openFiles.indexOf(path) - 1)] ?? null);
    } catch (error) {
      setProblem(messageOf(error));
    }
  }

  async function trashFolder() {
    if (trashing || operation.current || !trashPath) return;
    const contains = (path: string) => path.startsWith(trashPath + "/");
    const affected = [...buffers.current.values()].filter((file) => contains(file.path));
    setTrashing(true);
    setTrashError("");
    try {
      await Promise.all(affected.map(saveBuffer));
      await api.trashDirectory(project.root, trashPath);
      for (const file of affected) buffers.current.delete(file.path);
      const remaining = [...buffers.current.keys()];
      setTabs(remaining);
      if (activePath.current && contains(activePath.current)) focus(remaining.at(-1) ?? null);
      if (comparison && contains(project.root + "/" + comparison.path)) setComparison(null);
      recentFiles.current = recentFiles.current.filter((path) => !contains(path));
      navigation.current.back = navigation.current.back.filter(({ path }) => !contains(path));
      navigation.current.forward = navigation.current.forward.filter(({ path }) => !contains(path));
      refreshTree((number) => number + 1);
      refreshGit((number) => number + 1);
      setTrashPath("");
    } catch (error) {
      setTrashError(messageOf(error));
    } finally {
      setTrashing(false);
    }
  }

  async function reloadFile(file: Buffer) {
    if (!window.confirm("Reload this file from disk and discard its unsaved edits?")) return;
    try {
      window.clearTimeout(file.timer);
      const disk = await api.read(file.root, file.path);
      Object.assign(file, disk, { saved: disk.contents, saveError: undefined, editorVersion: file.editorVersion + 1 });
      renderBuffers();
    } catch (error) {
      setProblem(messageOf(error));
    }
  }

  function currentLocation(): Location | null {
    const path = activePath.current;
    const position = editor.current?.position();
    return path && position ? { path, ...position } : null;
  }

  function jump(target: Location) {
    const place = currentLocation();
    if (place && (target.path !== place.path || target.line !== place.line || target.column !== place.column)) {
      navigation.current.back.push(place);
      navigation.current.forward.length = 0;
    }
    void openDocument(target.path, { ...target, height: place?.height }).catch((error: unknown) => setProblem(messageOf(error)));
  }

  function travel(direction: "back" | "forward") {
    const destination = navigation.current[direction].pop();
    const place = currentLocation();
    if (destination && place) navigation.current[direction === "back" ? "forward" : "back"].push(place);
    if (destination) void openDocument(destination.path, destination).catch((error: unknown) => setProblem(messageOf(error)));
  }

  function askLanguage(kind: Exclude<LanguageKind, "semantic">, at?: PreviewPosition) {
    if (diffPath) return;
    const view = current.current;
    const path = activePath.current;
    const file = path ? buffers.current.get(path) : undefined;
    if (!view?.configured || !file || !isCpp(file.path)) return;
    const filePath = file.path;
    const position = at ?? editor.current?.position();
    const requestedContents = file.contents;
    setProblem("");
    setNotice(`Finding ${kind}…`);
    function lookup() {
      const result = api.language(view.root, kind, filePath, requestedContents, position);
      if (kind !== "declaration") return result;
      return result.then((reply) => reply.items.length ? reply : api.language(view.root, "definition", filePath, requestedContents, position));
    }
    void lookup().then((result) => {
      if (current.current !== view || activePath.current !== file.path || file.contents !== requestedContents || result.kind !== "locations") return;
      setNotice("");
      if (kind === "references" || result.items.length > 1) {
        setReferences(result.items);
        setDock("references");
      } else if (result.items[0]) {
        jump(result.items[0]);
      } else {
        setNotice(`No ${kind} found at the caret.`);
      }
    }).catch((error: unknown) => {
      setNotice("");
      setProblem(messageOf(error));
    });
  }

  useEffect(() => {
    if (!project?.configured || !buffer || !isCpp(buffer.path)) {
      setLanguageStatus("");
      return;
    }
    let stale = false;
    const contents = buffer.contents;
    const timeout = window.setTimeout(() => {
      setLanguageStatus("clangd…");
      void api.language(project.root, "semantic", buffer.path, contents).then((reply) => {
        if (stale || reply.kind !== "tokens") return;
        editor.current?.applyTokens(reply.items);
        setLanguageStatus("clangd");
      }).catch((error: unknown) => {
        if (!stale) setLanguageStatus(messageOf(error));
      });
    }, 320);
    return () => { stale = true; window.clearTimeout(timeout); };
  }, [project?.root, project?.configured, project?.settings.tools.clangd, buffer?.path, buffer?.contents, buffer?.editorVersion, modelRevision]);

  useEffect(() => {
    if (!visible) return;
    function shortcuts(event: KeyboardEvent) {
      if (event.defaultPrevented || event.isComposing || document.querySelector(".trust-dialog, .search-dialog")) return;
      const key = event.key.toLowerCase();
      shift.current.pressed = key === "shift" && !event.repeat && !event.metaKey && !event.ctrlKey && !event.altKey;
      if (key !== "shift") shift.current.time = 0;
      if (showSettings) {
        if (key === "escape") setShowSettings(false);
        return;
      }
      if (event.metaKey && !event.shiftKey && !event.ctrlKey && (key === "b" || event.code === "KeyB")) {
        event.preventDefault();
        askLanguage(event.altKey ? "definition" : "declaration");
      } else if (event.altKey && key === "f7") {
        event.preventDefault();
        askLanguage("references");
      } else if (event.metaKey && (key === "[" || (event.altKey && key === "arrowleft"))) {
        event.preventDefault();
        travel("back");
      } else if (event.metaKey && (key === "]" || (event.altKey && key === "arrowright"))) {
        event.preventDefault();
        travel("forward");
      } else if (event.metaKey && event.shiftKey && key === "o" || event.metaKey && key === "e") {
        event.preventDefault();
        setSearchMode("files");
      } else if (event.ctrlKey && !event.metaKey && key === "r") {
        event.preventDefault();
        invokeProjectAction.current(projectActionDefinitions.run.id);
      } else if (event.ctrlKey && !event.metaKey && key === "d" && project.selectedTarget) {
        event.preventDefault();
        startDebug();
      } else if (debug?.status === "paused" && !event.metaKey && !event.altKey && ["f7", "f8", "f9"].includes(key)) {
        event.preventDefault();
        debugAction(key === "f7" ? "stepIn" : key === "f9" ? "continue" : event.shiftKey ? "stepOut" : "next");
      } else if (event.metaKey && key === "f9" && project) {
        event.preventDefault();
        invokeProjectAction.current(projectActionDefinitions.build.id);
      } else if (event.metaKey && !event.shiftKey && key === "o") {
        event.preventDefault();
        void choose();
      } else if (event.metaKey && key === "," && project && !busy) {
        event.preventDefault();
        setProblem("");
        setShowSettings(true);
      }
    }
    function released(event: KeyboardEvent) {
      if (event.key !== "Shift" || !shift.current.pressed) return;
      shift.current.pressed = false;
      const now = performance.now();
      if (shift.current.time && now - shift.current.time < 430 && !showSettings) {
        setSearchMode("all");
        shift.current.time = 0;
      } else shift.current.time = now;
    }
    function sideButton(event: MouseEvent) {
      if (event.button !== 3 && event.button !== 4) return;
      event.preventDefault();
      travel(event.button === 3 ? "back" : "forward");
    }
    window.addEventListener("keydown", shortcuts, true);
    window.addEventListener("keyup", released, true);
    window.addEventListener("auxclick", sideButton);
    return () => {
      window.removeEventListener("keydown", shortcuts, true);
      window.removeEventListener("keyup", released, true);
      window.removeEventListener("auxclick", sideButton);
    };
  });

  const stop = () => { if (project) void api.stop(project.root).catch((error: unknown) => setProblem(messageOf(error))); };
  function enableCMake() {
    void task(async () => {
      const enabled = await api.enableCMake(project.root);
      publish(enabled);
      await operate(enabled, "reload");
    });
  }
  function openTerminal() {
    if (phase === "build" && operation.current) keepTerminal.current = true;
    setTerminalOpened(true);
    setDock("terminal");
  }

  function reloadGit() {
    refreshGit((version) => version + 1);
  }

  async function applyGitChanges(action: GitChangeAction, changes: GitChange[]) {
    if (operation.current) throw new Error("Wait for the current project operation to finish.");
    operation.current = true;
    const affected = changes.flatMap(({ path }) => {
      const file = buffers.current.get(`${project.root}/${path}`);
      return file ? [file] : [];
    });
    let resetStarted = false;
    try {
      await Promise.all(affected.map(saveBuffer));
      resetStarted = action === "reset";
      await api.gitApplyChanges(project.root, action, changes);
    } finally {
      if (resetStarted) {
        await Promise.all(affected.map(async (file) => {
          const disk = await api.read(file.root, file.path).catch(() => null);
          if (disk && !file.saving && !file.composing && file.contents === file.saved) {
            Object.assign(file, disk, { saved: disk.contents, saveError: undefined, editorVersion: file.editorVersion + 1 });
          }
        }));
        renderBuffers();
        refreshTree((version) => version + 1);
      }
      operation.current = false;
      reloadGit();
    }
  }

  async function stageGitHunk(path: string, hunk: GitHunk) {
    if (operation.current) throw new Error("Wait for the current project operation to finish.");
    operation.current = true;
    setBusy(true);
    try {
      const file = buffers.current.get(`${project.root}/${path}`);
      if (file) await saveBuffer(file);
      await api.gitStageHunk(project.root, path, hunk);
    } finally {
      operation.current = false;
      setBusy(false);
      reloadGit();
    }
  }
  const buildDisabled = busy || showSettings || !project.cmakeEnabled;
  const targetActionDisabled = buildDisabled || !project.selectedTarget || project.targetMissing;
  function projectCommand<T extends ProjectAction>(action: T) {
    const disabled = action === "build" ? buildDisabled : targetActionDisabled;
    return {
      ...projectActionDefinitions[action],
      disabled,
      run: () => { if (!disabled) perform(action); },
    };
  }
  const buildCommand = projectCommand("build");
  const runCommand = projectCommand("run");
  const projectCommands = [buildCommand, projectCommand("buildTarget"), runCommand];
  invokeProjectAction.current = (id) => {
    if (visible) projectCommands.find((command) => command.id === id)?.run();
  };
  useEffect(() => {
    if (visible) void api.projectActionsEnabled(!buildCommand.disabled, !runCommand.disabled).catch(() => {});
  }, [visible, buildCommand.disabled, runCommand.disabled]);
  const showCodeNavigation = !!active && isCpp(active) && !diffPath;
  return (
    <div className="workbench" hidden={!visible}>
      <header className="topbar workbench-topbar" data-tauri-drag-region>
        {project && <div className="topbar-identity" data-tauri-drag-region>
          <ProjectMenu key={project.root} project={project} projects={projects} recent={recent} busy={false}
            choose={() => void choose()} chooseCMake={() => void choose(true)} closeProject={closeProject}
            openRecent={(path) => void openRecent(path)} />
          <span className="branch-name" title={gitBranch ?? "Version Control"} data-tauri-drag-region>
            <Icon name="branch" /><span data-tauri-drag-region>{gitBranch ?? "Version Control"}</span>
          </span>
        </div>}
        <div className="topbar-spacer" data-tauri-drag-region />
        {project && <nav className="actions" aria-label="Project controls">
          <div className="action-group">
            <button type="button" className="icon-button" aria-label="Back" title="Back (⌘[)"
              disabled={!navigation.current.back.length} onClick={() => travel("back")}><Icon name="arrowLeft" /></button>
            <button type="button" className="icon-button" aria-label="Forward" title="Forward (⌘])"
              disabled={!navigation.current.forward.length} onClick={() => travel("forward")}><Icon name="arrowRight" /></button>
          </div>
          <div className="action-group">
            <div className="toolbar-select">
              <select aria-label="Build type" title={pendingBuildType ? "Configuring " + pendingBuildType : project.buildDir}
                value={pendingBuildType ?? project.settings.buildType} disabled={busy || !project.cmakeEnabled}
                onChange={(event) => apply({ ...project.settings, buildType: event.target.value as BuildType })}>
                {buildTypes.map((type) => <option key={type}>{type}</option>)}
              </select>
              <Icon name="chevron" />
            </div>
            <div className="toolbar-select">
              <select className={`target-select ${project.targetMissing ? "target-missing" : ""}`} aria-label="Executable target"
                title={project.targetMissing ? `${project.selectedTarget ?? "Selected target"} is unavailable` : project.selectedTarget ?? "Executable target"}
                value={project.selectedTarget ?? ""}
                disabled={busy || !project.targets.length} onChange={(event) => selectTarget(event.target.value)}>
                {project.targetMissing && <option value={project.selectedTarget ?? ""}>× {project.selectedTarget}</option>}
                {!project.targets.length && !project.targetMissing && <option value="">No executable target</option>}
                {project.targets.map((target) => <option key={target.name}>{target.name}</option>)}
              </select>
              <Icon name="chevron" />
            </div>
          </div>
          <div className="action-group">
            <button type="button" className="icon-button" aria-label={buildCommand.label} disabled={buildCommand.disabled}
              onClick={buildCommand.run} title={`${buildCommand.label} (${buildCommand.detail})`}><Icon name="build" /></button>
            {phase === "run" && busy
              ? <button className="icon-button stop" type="button" aria-label="Stop Running" title="Stop Running"
                onClick={stop}><Icon name="stop" /></button>
              : <button className="icon-button run-action" type="button" aria-label="Run" title={`${runCommand.label} (${runCommand.detail})`}
                disabled={runCommand.disabled} onClick={runCommand.run}><Icon name="run" /></button>}
            <button type="button" className="icon-button" aria-label="Debug" disabled={busy || !project.selectedTarget || (!!debug && debug.status !== "ended")}
              title="Debug (⌃D)" onClick={startDebug}><Icon name="debug" /></button>
          </div>
          <div className="action-group utility-actions">
            <button type="button" className="icon-button" aria-label="Search Everywhere" title="Search Everywhere (Shift Shift)"
              onClick={() => setSearchMode("all")}><Icon name="search" /></button>
            <button type="button" className="icon-button" aria-label="Settings" disabled={busy}
              onClick={() => { setProblem(""); setShowSettings(true); }} title="Project settings (⌘,)"><Icon name="settings" /></button>
          </div>
        </nav>}
      </header>
      {projects.length > 1 && <nav className="project-tabs" aria-label="Open projects">
        {projects.map(({ root, name }) => <button key={root} title={root} aria-current={root === project.root ? "page" : undefined} onClick={() => switchProject(root)}>
          <strong>{name}</strong>{activeFiles[root] && <span>{activeFiles[root]}</span>}
        </button>)}
      </nav>}
      <div className="workspace-frame">
        <nav className="tool-rail" aria-label="Workspace tools">
          <div className="tool-rail-group">
            <button type="button" className="icon-button" title="Project" aria-label="Project" aria-pressed={sidePanel === "project"}
              onClick={() => { setSidePanel("project"); setComparison(null); }}><Icon name="project" /><span>Project</span></button>
            <button type="button" className="icon-button" title="Show working tree changes" aria-label="Changes" aria-pressed={sidePanel === "changes"}
              onClick={() => { setSidePanel("changes"); reloadGit(); }}><Icon name="changes" /><span>Changes</span></button>
          </div>
          <div className="tool-rail-group">
            {outputTools.map(([stage, label]) => <button type="button" key={stage} className="icon-button"
              title={`Show ${label} output${logs[stage].status === "failed" ? " · failed" : ""}`}
              aria-label={`Show ${label} output`} aria-pressed={dock === stage}
              data-output-failed={logs[stage].status === "failed" || undefined}
              onClick={() => setDock(stage)}><Icon name={stage} /><span>{label}</span></button>)}
            <button type="button" className="icon-button" title="Show Terminal" aria-pressed={dock === "terminal"} onClick={openTerminal}><Icon name="terminal" /><span>Terminal</span></button>
            {debug && <button type="button" className="icon-button" title="Show Debugger" aria-pressed={dock === "debug"} onClick={() => setDock("debug")}><Icon name="debug" /><span>Debug</span></button>}
            <button type="button" className="icon-button" title="Show Git history" aria-label="Git" aria-pressed={dock === "git"}
              onClick={() => setDock((current) => current === "git" ? null : "git")}><Icon name="branch" /><span>Git</span></button>
          </div>
        </nav>
        <div className="workspace-stack">
          <div className="workspace">
          <div className="pane-slot">
            <div className="pane-slot" hidden={sidePanel !== "project"}>
              <ProjectTree key={project.root} project={project} active={active} refresh={treeRevision} open={showFile}
                requestTrash={(path) => { setTrashError(""); setTrashPath(path); }} />
            </div>
            {sidePanel === "changes" && <ChangesPane root={project.root} refresh={gitRevision} selected={comparison}
              select={compare} reload={reloadGit} apply={applyGitChanges} />}
          </div>
          <main className="editor-pane">
            {tabs.length > 0 && <div className="editor-toolbar">
              <div className="file-tabs" role="tablist" aria-label="Open files">
                {tabs.map((path) => {
                  const file = buffers.current.get(path);
                  const dirty = file?.contents !== file?.saved;
                  return <div key={path} className={`file-tab ${active === path ? "current" : ""}`}>
                    <button type="button" role="tab" aria-selected={active === path} title={path} onClick={() => focus(path)}>
                      <FileMark name={basename(path)} />{basename(path)}
                      {dirty && <span className="dirty" aria-label="Unsaved changes">●</span>}
                    </button>
                    <button type="button" className="tab-close" aria-label={`Close ${basename(path)}`} onClick={() => void closeTab(path)}>×</button>
                  </div>;
                })}
              </div>
              {showCodeNavigation && <nav aria-label="Code navigation" className="navigation">
                <button type="button" title="Go to definition (⌥⌘B)" disabled={!project.configured} onClick={() => askLanguage("definition")}>Definition</button>
                <button type="button" title="Find references (⌥F7)" disabled={!project.configured} onClick={() => askLanguage("references")}>References</button>
              </nav>}
            </div>}
            {(needsReload || problem || buffer?.saveError || notice) && <div className="editor-notices">
              {needsReload && <div className="notice"><span>CMake files changed.</span><button onClick={() => perform("reload")} disabled={busy}>Reload CMake</button></div>}
              {problem && <div className="notice error" role="alert"><span>{problem}</span><button onClick={() => setProblem("")} aria-label="Dismiss message">×</button></div>}
              {buffer?.saveError && <div className="notice error" role="alert"><span>{buffer.saveError}</span>
                <button onClick={() => void saveBuffer(buffer).catch(() => {})}>Retry save</button>
                <button onClick={() => void reloadFile(buffer)}>Reload from disk</button>
              </div>}
              {notice && <div className="notice" role="status">{notice}</div>}
            </div>}
            {comparison ? <GitComparison key={gitSelectionKey(comparison)} root={project.root} selection={comparison} refresh={gitRevision} working={diffBuffer}
              stage={(hunk) => stageGitHunk(comparison.path, hunk)}
              change={(contents) => { if (diffBuffer) changed(diffBuffer, contents); }}
              blur={() => { if (diffBuffer && !diffBuffer.composing) void saveBuffer(diffBuffer).catch(() => {}); }}
              compose={(composing) => { if (diffBuffer) compose(diffBuffer, composing); }}
              previous={diffIndex > 0 ? (withChange) => compare(diffFiles[diffIndex - 1], diffFiles, withChange ? "last" : undefined) : undefined}
              next={diffIndex >= 0 && diffIndex < diffFiles.length - 1 ? (withChange) => compare(diffFiles[diffIndex + 1], diffFiles, withChange ? "first" : undefined) : undefined}
              initialEdge={diffEdge}
              close={() => setComparison(null)} />
              : buffer ? <Editor key={`${buffer.path}:${buffer.editorVersion}`} ref={editor} path={buffer.path}
              contents={buffer.contents} readOnly={buffer.readOnly} initial={buffer.position} scrollTop={buffer.scrollTop}
              onChange={(contents) => changed(buffer, contents)} onPosition={(position, top) => updatePosition(buffer, position, top)}
              onComposition={(composing) => compose(buffer, composing)}
              onBlur={() => { if (!buffer.composing) void saveBuffer(buffer).catch(() => {}); }}
              attribution={attribution}
              breakpoints={breakpoints[buffer.path] ?? noBreakpoints}
              debugLine={debug?.status === "paused" && debug.frame?.path === buffer.path ? debug.frame.line : undefined}
              onBreakpoint={(line) => toggleBreakpoint(buffer.path, line)}
              onDefinition={(position) => askLanguage("definition", position)}
              onNavigate={(kind, position) => askLanguage(kind, position)} />
              : <div className="editor-empty">
                <div className="editor-shortcuts">
                  <dl aria-label="编辑器快捷键">
                    {emptyShortcuts.map(([name, shortcut]) => <Fragment key={name}>
                      <dt>{name}</dt><dd><kbd>{shortcut}</kbd></dd>
                    </Fragment>)}
                  </dl>
                  <p>将文件拖到此处打开</p>
                </div>
              </div>}
          </main>
          </div>
          {dock && dock !== "terminal" && dock !== "debug" && dock !== "git" && <Dock tab={dock} select={setDock} logs={logs} references={references} project={project} navigate={jump}
            busy={busy} configuring={phase === "cmake" && logs.cmake.status === "active"}
            stopConfiguration={() => void api.stopConfigure(project.root).catch((error) => setProblem(messageOf(error)))}
            configure={() => perform("reload")}
            collapse={() => setDock(null)} />}
          {dock === "git" && <GitHistoryPane root={project.root} refresh={gitRevision} selected={comparison}
            select={compare} reload={reloadGit} close={() => setDock(null)} />}
          {terminalOpened && <TerminalPane root={project.root} visible={visible && dock === "terminal"}
            appearance={effectiveAppearance} light={light} close={() => setDock(null)} />}
          {dock === "debug" && debug && <section className="dock" aria-label="Debugger">
            <div className="dock-toolbar"><div className="dock-tabs">
              <button onClick={() => debugAction("continue")} disabled={debug.status !== "paused"}>Continue</button>
              <button onClick={() => debugAction("next")} disabled={debug.status !== "paused"}>Step Over</button>
              <button onClick={() => debugAction("stepIn")} disabled={debug.status !== "paused"}>Step Into</button>
              <button onClick={() => debugAction("stepOut")} disabled={debug.status !== "paused"}>Step Out</button>
              <button onClick={() => debugAction("pause")} disabled={debug.status !== "running"}>Pause</button>
              <button onClick={() => debugAction("disconnect")} disabled={debug.status === "ended"}>Stop</button>
            </div><button onClick={() => setDock(null)} aria-label="Hide debugger">−</button></div>
            <div className="debug-frame">{debug.frame ? `${debug.frame.name} · ${basename(debug.frame.path ?? "")}:${debug.frame.line + 1}` : `Debugger ${debug.status}`}</div>
            <div className="debug-locals" aria-label="Local variables">{debug.variables.map(({ name, value, type }, index) =>
              <div key={`${name}:${index}`}><strong>{name}</strong><span>{type}</span><code>{value}</code></div>)}</div>
          </section>}
        </div>
      </div>
      <footer className="statusbar">
        {project && <>
          <button type="button" aria-label="Show output" onClick={() => setDock(dock ? null : phase ?? "cmake")}>◫ Output</button>
          {project.cmakeEnabled ? <button type="button" disabled={busy} onClick={() => perform("reload")}>{busy ? phase === "cmake" ? "Configuring…" : phase === "build" ? "Building…" : phase === "run" ? "Running" : "Working…" : project.configured ? "CMake ready" : "Reload CMake"}</button>
            : project.hasCmake && <button type="button" disabled={busy} onClick={enableCMake}>Enable CMake</button>}
          <span className="status-path" title={active ?? project.buildDir}>{active ? relative(project.root, active) : relative(project.root, project.buildDir)}</span>
        </>}
        <div className="topbar-spacer" />
        {buffer && <><span className="language-status" title={languageStatus}>{languageStatus}</span><span>Ln {cursor.line + 1}, Col {cursor.column + 1}</span>
          <span>{buffer.contents.includes("\r\n") ? "CRLF" : "LF"}</span><span>UTF-8</span>{buffer.readOnly && <span>Read only</span>}</>}
        <span>{version}</span>
      </footer>
      {showSettings && project && <SettingsForm project={project} apply={apply} close={() => setShowSettings(false)} problem={problem}
        appearance={appearance} previewAppearance={previewAppearance} applyAppearance={(value) => {
          applyAppearance(value);
          setShowSettings(false);
        }} />}
      {trashPath && <div className="modal-backdrop"><section className="trust-dialog" role="alertdialog" aria-modal="true"
        aria-label="Move folder to Trash" onKeyDown={(event) => { if (event.key === "Escape" && !trashing) setTrashPath(""); }}>
        <h2>Move folder to Trash?</h2><p>{trashPath}</p>
        {trashError && <p className="settings-field-error" role="alert">{trashError}</p>}
        <footer><button autoFocus disabled={trashing} onClick={() => setTrashPath("")}>Cancel</button>
          <button className="stop" disabled={trashing || busy} onClick={() => void trashFolder()}>Move to Trash</button></footer>
      </section></div>}
      {searchMode && <Search root={project.root} filesOnly={searchMode === "files"} recent={recentFiles.current}
        openFile={showFile} close={() => setSearchMode(null)} actions={[
          { label: "Open Project", run: () => void choose() },
          { label: "Reload CMake", run: () => perform("reload") },
          ...projectCommands,
          { label: "Go to Declaration", run: () => askLanguage("declaration") },
          { label: "Go to Definition", run: () => askLanguage("definition") },
          { label: "Go to Implementation", run: () => askLanguage("implementation") },
          { label: "Project Settings", run: () => setShowSettings(true) },
          { label: "Open Terminal", run: openTerminal },
        ]} />}
      {targetWarning && <div className="modal-backdrop"><section className="trust-dialog" role="alertdialog" aria-modal="true" aria-label="Unavailable target">
        <h2>Target unavailable</h2><p>{targetWarning} is no longer available. Choose another executable target.</p>
        <footer><button autoFocus onClick={() => setTargetWarning("")}>Close</button></footer>
      </section></div>}
    </div>
  );
}
