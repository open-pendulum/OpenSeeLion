import { useEffect, useState, type FormEvent } from "react";
import { Menu } from "@tauri-apps/api/menu";
import { LogicalPosition } from "@tauri-apps/api/dpi";
import { defaultAppearance, fonts, themes, type Appearance } from "./appearance";
import { open as pickDirectory } from "@tauri-apps/plugin-dialog";
import { api, basename, buildTypes, messageOf, relative, type Location, type Project, type Settings, type Stage, type ToolName, type TreeEntry } from "./api";
import { Icon } from "./Icon";

export type DockTab = Stage | "references";

export interface StageLog {
  text: string;
  status: "idle" | "active" | "done" | "failed";
}

const stageNames: Record<Stage, string> = { cmake: "CMake", build: "Build", run: "Run" };

function fileMark(name: string) {
  if (name === "CMakeLists.txt" || name.endsWith(".cmake")) return { label: "△", kind: "cmake" };
  if (/\.(?:c|cc|cpp|cxx)$/i.test(name)) return { label: name.endsWith(".c") ? "C" : "C+", kind: "code" };
  if (/\.(?:h|hh|hpp|hxx)$/i.test(name)) return { label: "H", kind: "header" };
  if (name.endsWith(".json")) return { label: "{ }", kind: "data" };
  return { label: "·", kind: "text" };
}

export function FileMark({ name }: { name: string }) {
  const icon = fileMark(name);
  return <span className={`file-mark mark-${icon.kind}`} aria-hidden="true">
    {icon.kind === "text" ? <Icon name="file" /> : icon.label}
  </span>;
}

export function ProjectTree({ project, active, refresh, open, requestTrash }: {
  project: Project; active: string | null; refresh: number; open: (path: string) => void; requestTrash: (path: string) => void;
}) {
  return (
    <aside className="project-pane" aria-label="Project tree">
      <div className="pane-title">Project</div>
      <div className="tree-scroll">
        <Folder root={project.root} refresh={refresh} openFile={open} active={active}
          path={project.root} name={project.name} generated={false} depth={0} requestTrash={requestTrash} initialOpen />
      </div>
    </aside>
  );
}

function Folder({ root, path, name, generated, depth, refresh, openFile, active, requestTrash, initialOpen = false }: {
  root: string; path: string; name: string; generated: boolean; depth: number; refresh: number;
  openFile: (path: string) => void; active: string | null; initialOpen?: boolean;
  requestTrash: (path: string) => void;
}) {
  const [expanded, setExpanded] = useState(initialOpen);
  const [entries, setEntries] = useState<TreeEntry[]>([]);
  const [problem, setProblem] = useState("");
  useEffect(() => {
    if (active?.startsWith(path + "/")) setExpanded(true);
  }, [active, path]);
  useEffect(() => {
    if (!expanded) return;
    let cancelled = false;
    let pending = false;
    function load() {
      if (pending) return;
      pending = true;
      void api.list(root, path).then((result) => {
      if (cancelled) return;
      setEntries((old) => old.length === result.length && old.every((entry, index) =>
        entry.path === result[index].path && entry.generated === result[index].generated &&
        entry.directory === result[index].directory
      ) ? old : result);
      setProblem("");
      }).catch((error: unknown) => {
      if (!cancelled) setProblem(messageOf(error));
      }).finally(() => { pending = false; });
    }
    load();
    const poll = window.setInterval(load, 1_100);
    return () => { cancelled = true; window.clearInterval(poll); };
  }, [root, path, refresh, expanded]);
  return (
    <>
      <button type="button" className={`tree-row${depth === 0 ? " tree-root" : ""}${generated ? " generated" : ""}`}
        style={{ paddingLeft: 9 + depth * 13 }} onClick={() => setExpanded(!expanded)}
        onContextMenu={depth === 0 ? undefined : (event) => {
          event.preventDefault();
          const position = new LogicalPosition(event.clientX, event.clientY);
          void Menu.new({ items: [
            { text: expanded ? "Collapse" : "Expand", action: () => setExpanded(!expanded) },
            { item: "Separator" },
            { text: "Delete…", action: () => requestTrash(path) },
          ] }).then(async (menu) => {
            try { await menu.popup(position); }
            finally { await menu.close(); }
          }).catch((error: unknown) => setProblem(messageOf(error)));
        }}
        aria-expanded={expanded} title={path}>
        <span className="disclosure" aria-hidden="true"><Icon name="chevron" /></span>
        <span className="folder-mark" aria-hidden="true"><Icon name="project" /></span>
        <span className="tree-name">{name}</span>
        {generated && <span className="generated-label">build</span>}
      </button>
      {expanded && (problem ? <p className="tree-error">{problem}</p> : entries.map((entry) => (
        entry.directory ? <Folder key={entry.path} root={root} path={entry.path} name={entry.name}
          generated={entry.generated} depth={depth + 1} refresh={refresh} openFile={openFile} active={active} requestTrash={requestTrash} />
          : <button type="button" key={entry.path} title={entry.path}
            ref={entry.path === active ? centerTreeRow : undefined}
            className={`tree-row file-row ${entry.path === active ? "selected" : ""}`}
            style={{ paddingLeft: 9 + (depth + 1) * 13 }} onClick={() => openFile(entry.path)}>
            <span className="disclosure" aria-hidden="true" />
            <FileMark name={entry.name} /><span className="tree-name">{entry.name}</span>
          </button>
      )))}
    </>
  );
}

function centerTreeRow(row: HTMLButtonElement | null) {
  row?.scrollIntoView({ block: "center", inline: "nearest" });
}

const settingsSections = ["CMake", "Toolchain", "Run", "Appearance"] as const;

export function SettingsForm({ project, apply, close, problem, appearance, previewAppearance, applyAppearance }: {
  project: Project; apply: (settings: Settings) => void; close: () => void; problem: string;
  appearance: Appearance; previewAppearance: (value: Appearance | null) => void; applyAppearance: (value: Appearance) => void;
}) {
  const [draft, setDraft] = useState(project.settings);
  const [args, setArgs] = useState(project.settings.cmakeArgs.join("\n"));
  const [buildArgs, setBuildArgs] = useState(project.settings.buildArgs.join("\n"));
  const [section, setSection] = useState<(typeof settingsSections)[number]>("CMake");
  const [missingBuildDir, setMissingBuildDir] = useState(false);
  const [display, setDisplay] = useState(appearance);
  useEffect(() => () => previewAppearance(null), [previewAppearance]);
  function changeAppearance(value: Appearance) {
    setDisplay(value);
    previewAppearance(value);
  }
  const toolNames: Record<ToolName, string> = {
    cmake: "CMake", ninja: "Ninja", cc: "C compiler", cxx: "C++ compiler", clangd: "clangd", lldb: "lldb-dap",
  };
  const onSubmit = (event: FormEvent) => {
    event.preventDefault();
    if (section === "Appearance") { applyAppearance(display); return; }
    const buildDir = draft.buildDir.trim();
    if (!buildDir) {
      setMissingBuildDir(true);
      setSection("CMake");
      return;
    }
    const tools = { ...draft.tools };
    for (const name of Object.keys(tools) as ToolName[]) tools[name] = tools[name].trim();
    apply({
      ...draft,
      buildDir,
      runWorkingDir: draft.runWorkingDir.trim(),
      cmakeArgs: args.split("\n").map((arg) => arg.trim()).filter(Boolean),
      buildArgs: buildArgs.split("\n").map((arg) => arg.trim()).filter(Boolean),
      tools,
    });
  };
  return (
    <div className="modal-backdrop settings-backdrop" onMouseDown={(event) => { if (event.target === event.currentTarget) close(); }}>
      <form className="settings" onSubmit={onSubmit} role="dialog" aria-modal="true" aria-labelledby="settings-title">
        <div className="settings-heading">
          <h2 id="settings-title">Project settings</h2>
          <button type="button" onClick={close} aria-label="Close settings">×</button>
        </div>
        <div className="settings-body">
          <nav className="settings-nav" aria-label="Settings sections">
            {settingsSections.map((name) => (
              <button key={name} type="button" autoFocus={name === "CMake"}
                aria-current={section === name ? "page" : undefined} onClick={() => setSection(name)}>{name}</button>
            ))}
          </nav>
          <section className="settings-content" aria-labelledby="settings-section">
            <h3 id="settings-section">{section}</h3>
            {problem && <div className="notice error settings-error" role="alert">{problem}</div>}
            {section === "CMake" && <div className="settings-fields">
              <div className="settings-row">
                <label>Build directory prefix
                  <input required autoFocus={missingBuildDir} aria-invalid={missingBuildDir || undefined}
                    value={draft.buildDir} onChange={(event) => {
                      setDraft({ ...draft, buildDir: event.target.value });
                      setMissingBuildDir(false);
                    }} />
                  {missingBuildDir && <small role="alert" className="settings-field-error">Enter a build directory base.</small>}
                  <small>A build type suffix is appended.</small>
                </label>
                <label>Build type
                  <select value={draft.buildType} onChange={(event) => setDraft({ ...draft, buildType: event.target.value as Settings["buildType"] })}>
                    {buildTypes.map((type) => <option key={type}>{type}</option>)}
                  </select>
                </label>
              </div>
              <button type="button" onClick={() => void pickDirectory({ directory: true }).then((directory) => {
                if (typeof directory === "string") setDraft((old) => ({ ...old, buildDir: relative(project.root, directory) }));
              }).catch(() => {})}>Choose build directory prefix…</button>
              <label className="settings-checkbox"><input type="checkbox" checked={draft.autoConfigure}
                onChange={(event) => setDraft({ ...draft, autoConfigure: event.target.checked })} />Automatically configure when opening a project</label>
              <label className="settings-checkbox"><input type="checkbox" checked={draft.autoReload}
                onChange={(event) => setDraft({ ...draft, autoReload: event.target.checked })} />Automatically reload after CMake files change</label>
              <label>CMake arguments
                <textarea value={args} onChange={(event) => setArgs(event.target.value)} rows={4} spellCheck={false} />
                <small>One argument per line, for example -DMY_OPTION=ON.</small>
              </label>
              <label>Build arguments
                <textarea value={buildArgs} onChange={(event) => setBuildArgs(event.target.value)} rows={3} spellCheck={false} />
                <small>One Ninja argument per line.</small>
              </label>
            </div>}
            {section === "Toolchain" && <div className="settings-fields tools-grid">
              {(Object.keys(toolNames) as ToolName[]).map((tool) => <label key={tool}>{toolNames[tool]}
                <input value={draft.tools[tool]} placeholder={project.detected[tool] || "Not detected"}
                  onChange={(event) => setDraft({ ...draft, tools: { ...draft.tools, [tool]: event.target.value } })} />
              </label>)}
            </div>}
            {section === "Run" && <div className="settings-fields">
              <label>Run working directory
                <input value={draft.runWorkingDir} onChange={(event) => setDraft({ ...draft, runWorkingDir: event.target.value })}
                  placeholder="Use the CMake build directory" />
              </label>
            </div>}
            {section === "Appearance" && <div className="settings-fields">
              <label>Theme<select value={display.theme} onChange={(event) => changeAppearance({ ...display, theme: event.target.value as Appearance["theme"] })}>
                {themes.map((theme) => <option key={theme}>{theme}</option>)}
              </select></label>
              <label>Editor font<select value={display.font} onChange={(event) => changeAppearance({ ...display, font: event.target.value as Appearance["font"] })}>
                {fonts.map((font) => <option key={font}>{font}</option>)}
              </select></label>
              <label>Font size ({display.size} px)<input type="range" min="9" max="36" value={display.size}
                onChange={(event) => changeAppearance({ ...display, size: event.target.valueAsNumber })} /></label>
              <label>Line spacing ({display.spacing})<input type="range" min="1" max="2.5" step="0.05" value={display.spacing}
                onChange={(event) => changeAppearance({ ...display, spacing: event.target.valueAsNumber })} /></label>
              <button type="button" onClick={() => changeAppearance(defaultAppearance)}>Restore defaults</button>
            </div>}
          </section>
        </div>
        <div className="settings-footer"><button type="button" onClick={close}>Cancel</button><button className="primary" type="submit">Apply</button></div>
      </form>
    </div>
  );
}

export function Dock({ tab, select, logs, references, project, navigate, collapse, busy, configuring, stopConfiguration, configure }: {
  tab: DockTab; select: (tab: DockTab) => void; logs: Record<Stage, StageLog>; references: Location[] | null;
  project: Project; navigate: (location: Location) => void; collapse: () => void;
  busy: boolean; configuring: boolean; stopConfiguration: () => void; configure: () => void;
}) {
  const log = tab === "references" ? null : logs[tab];
  const [output, setOutput] = useState<HTMLPreElement | null>(null);
  useEffect(() => {
    if (output) output.scrollTop = output.scrollHeight;
  }, [output, log?.text, tab]);
  const content = log ? <pre className="output-text" ref={setOutput} aria-label={`${stageNames[tab as Stage]} output`}>
    {tab === "build" && log.text ? <BuildDiagnostics log={log.text} project={project} navigate={navigate} /> : log.text || "No output yet."}
  </pre> : <div className="reference-list">
    {references?.length === 0 && <p>No references in this project.</p>}
    {references?.map((location) => <button type="button" key={`${location.path}:${location.line}:${location.column}`} onClick={() => navigate(location)}>
      <FileMark name={basename(location.path)} />
      <span>{relative(project.root, location.path)}</span>
      <span className="reference-line">{location.line + 1}:{location.column + 1}</span>
    </button>)}
  </div>;
  return (
    <section className="dock" aria-label="Output">
      <div className="dock-toolbar">
        <div className="dock-tabs" role="tablist" aria-label="Output views">
          {(Object.keys(stageNames) as Stage[]).map((stage) => (
            <button type="button" key={stage} role="tab" aria-selected={tab === stage} onClick={() => select(stage)}>
              <span className={`log-dot ${logs[stage].status}`} aria-hidden="true" />{stageNames[stage]}
            </button>
          ))}
          {references && <button type="button" role="tab" aria-selected={tab === "references"} onClick={() => select("references")}>References <span>{references.length}</span></button>}
        </div>
        <button type="button" className="dock-hide" onClick={collapse} aria-label="Hide output">−</button>
      </div>
      {tab === "cmake" ? <div className="cmake-output">
        <div className="cmake-actions" role="group" aria-label="CMake controls">
          <button type="button" className="icon-button" aria-label="Reload CMake" title="Reload CMake"
            disabled={!project.cmakeEnabled || busy} onClick={configure}><Icon name="refresh" /></button>
          <button type="button" className="icon-button cmake-stop" aria-label="Stop Configuration" title="Stop Configuration"
            disabled={!configuring} onClick={stopConfiguration}><Icon name="stop" /></button>
        </div>
        <div className="cmake-output-main">
          <details className="cmake-details"><summary>Configuration details</summary>
            <div><strong>Build directory</strong> {project.buildDir}</div>
            <div><strong>Compilation database</strong> {project.buildDir}/compile_commands.json</div>
            <div><strong>Targets</strong> {project.targets.map(({ name }) => name).join(", ") || "—"}</div>
          </details>
          {content}
        </div>
      </div> : content}
    </section>
  );
}

function BuildDiagnostics({ log, project, navigate }: { log: string; project: Project; navigate: (location: Location) => void }) {
  return log.split("\n").map((raw, index) => {
    const line = raw.replace(/\x1b\[[0-?]*[ -/]*[@-~]/g, "");
    const diagnostic = /^(.+?):(\d+)(?::(\d+))?:\s*(?:fatal error|error|warning|note):/.exec(line);
    if (!diagnostic) return line + "\n";
    const [, file, row, column] = diagnostic;
    const path = file.startsWith("/") ? file : `${project.buildDir}/${file}`;
    return <span key={index}><button type="button" className="diagnostic-link" onClick={() =>
      navigate({ path, line: Number(row) - 1, column: (Number(column) || 1) - 1 })
    }>{file}:{row}{column && ":" + column}</button>{line.slice(file.length + row.length + 1 + (column ? column.length + 1 : 0))}{"\n"}</span>;
  });
}
