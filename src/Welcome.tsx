import { useEffect, useState, type FormEvent, type MouseEvent } from "react";
import { LogicalPosition } from "@tauri-apps/api/dpi";
import { Menu } from "@tauri-apps/api/menu";
import { homeDir } from "@tauri-apps/api/path";
import { open } from "@tauri-apps/plugin-dialog";
import appIcon from "../src-tauri/icons/icon.png";
import { api, messageOf } from "./api";
import { Icon } from "./Icon";
import { ProjectIcon, type RecentProject } from "./ProjectMenu";

const groupKey = "openseelion.projectGroups";

function readGroups(): string[] {
  try {
    const saved: unknown = JSON.parse(localStorage.getItem(groupKey) ?? "[]");
    return Array.isArray(saved) ? saved.filter((name): name is string => typeof name === "string") : [];
  } catch {
    return [];
  }
}

export function Welcome({ version, projects, busy, choose, enter, edit, remove, report }: {
  version: string;
  projects: RecentProject[];
  busy: boolean;
  choose: () => Promise<void>;
  enter: (path: string) => Promise<void>;
  edit: (root: string, change: Pick<RecentProject, "group" | "icon">) => void;
  remove: (root: string) => void;
  report: (message: string) => void;
}) {
  const [query, setQuery] = useState("");
  const [selected, setSelected] = useState("");
  const [home, setHome] = useState("");
  const [groups, setGroups] = useState(readGroups);
  const [newProject, setNewProject] = useState(false);
  const [newGroup, setNewGroup] = useState<RecentProject | null>(null);
  const [confirmRemoval, setConfirmRemoval] = useState<RecentProject | null>(null);
  const [groupName, setGroupName] = useState("");
  const [groupError, setGroupError] = useState("");
  const groupNames = [...new Set([...groups, ...projects.flatMap(({ group }) => group ? [group] : [])])];
  const search = query.trim().toLocaleLowerCase();
  const matches = projects.filter(({ name, root, group }) =>
    `${name} ${root} ${group ?? ""}`.toLocaleLowerCase().includes(search)
  );
  const sections = [
    { name: "", projects: matches.filter(({ group }) => !group) },
    ...groupNames.map((name) => ({ name, projects: matches.filter(({ group }) => group === name) })),
  ].filter((section) => section.projects.length);

  useEffect(() => {
    void homeDir().then((path) => setHome(path.replace(/\/$/, ""))).catch(() => {});
  }, []);

  async function selectIcon(root: string) {
    const path = await open({ title: "Choose a project icon", filters: [{ name: "Images", extensions: ["png", "jpg", "jpeg"] }] });
    if (typeof path !== "string") return;
    const bytes = await api.readProjectIcon(path);
    const mime = new Uint8Array(bytes)[0] === 0x89 ? "image/png" : "image/jpeg";
    const source = await createImageBitmap(new Blob([bytes], { type: mime }));
    const canvas = document.createElement("canvas");
    const scale = Math.min(1, 96 / Math.max(source.width, source.height));
    canvas.width = Math.max(1, Math.round(source.width * scale));
    canvas.height = Math.max(1, Math.round(source.height * scale));
    try {
      const context = canvas.getContext("2d");
      if (!context) throw new Error("Could not read that project icon.");
      context.drawImage(source, 0, 0, canvas.width, canvas.height);
      edit(root, { icon: canvas.toDataURL("image/png") });
    } finally {
      source.close();
    }
  }

  function createGroup(event: FormEvent) {
    event.preventDefault();
    if (!newGroup) return;
    const name = groupName.trim();
    if (!name || groupNames.some((group) => group.toLocaleLowerCase() === name.toLocaleLowerCase())) {
      setGroupError(name ? "A group with that name already exists." : "Enter a group name.");
      return;
    }
    const next = [...groupNames, name];
    setGroups(next);
    try { localStorage.setItem(groupKey, JSON.stringify(next)); } catch { /* Group remains available in this session. */ }
    edit(newGroup.root, { group: name });
    setNewGroup(null);
  }

  async function showMenu(project: RecentProject, position: LogicalPosition) {
    if (busy) return;
    setSelected(project.root);
    const run = (task: Promise<unknown>) => { void task.catch((error: unknown) => report(messageOf(error))); };
    const menu = await Menu.new({ items: [
      { text: "Open Project", action: () => run(enter(project.root)) },
      { text: "Show in Finder", action: () => run(api.revealProject(project.root)) },
      { text: "Copy Path", action: () => run(api.copyProjectPath(project.root)) },
      { item: "Separator" },
      { text: "New Project Group…", action: () => { setGroupName(""); setGroupError(""); setNewGroup(project); } },
      { text: "Move to Group", enabled: groupNames.some((name) => name !== project.group) || !!project.group, items: [
        { text: "Ungrouped", enabled: !!project.group, action: () => edit(project.root, { group: undefined }) },
        ...groupNames.map((name) => ({ text: name, enabled: name !== project.group, action: () => edit(project.root, { group: name }) })),
      ] },
      { item: "Separator" },
      { text: "Set Project Icon…", action: () => run(selectIcon(project.root)) },
      ...(project.icon ? [{ text: "Reset Project Icon", action: () => edit(project.root, { icon: undefined }) }] : []),
      { item: "Separator" },
      { text: "Remove from Recent Projects…", action: () => setConfirmRemoval(project) },
    ] });
    try { await menu.popup(position); }
    finally { await menu.close(); }
  }

  function contextMenu(event: MouseEvent<HTMLLIElement>, project: RecentProject) {
    event.preventDefault();
    void showMenu(project, new LogicalPosition(event.clientX, event.clientY)).catch((error: unknown) => report(messageOf(error)));
  }

  return <div className="workbench">
    <header className="topbar welcome-titlebar" data-tauri-drag-region />
    <main className="welcome">
      <aside className="welcome-sidebar" aria-label="OpenSeeLion">
        <div className="welcome-brand">
          <img src={appIcon} width={48} height={48} alt="" />
          <div><strong>OpenSeeLion</strong>{version && <span title={version}>{version}</span>}</div>
        </div>
        <div className="welcome-project-label"><Icon name="project" /> Projects</div>
      </aside>
      <section className="welcome-projects" aria-labelledby="recent-heading">
        <div className="welcome-actions">
          <label className="welcome-search">
            <Icon name="search" />
            <input type="search" aria-label="Search projects" placeholder="Search projects" value={query}
              onChange={(event) => setQuery(event.target.value)} />
          </label>
          <button type="button" disabled={busy} onClick={() => setNewProject(true)}>New Project…</button>
          <button className="primary" type="button" disabled={busy} onClick={() => void choose()}>Open…</button>
        </div>
        <h1 id="recent-heading">Recent Projects</h1>
        <div className="welcome-project-lists">
          {!matches.length && <p>{projects.length ? "No projects match your search." : "No recent projects."}</p>}
          {sections.map((section) => <div className="welcome-group" key={section.name}>
            {section.name && <h2>{section.name}</h2>}
            <ul aria-label={section.name || "Recent projects"}>
              {section.projects.map((project) => {
                const { root, name, icon } = project;
                const path = home && root.startsWith(home + "/") ? "~" + root.slice(home.length) : root;
                return <li key={root} data-selected={selected === root || undefined} onContextMenu={(event) => contextMenu(event, project)}>
                  <button className="welcome-project-row" type="button" title={root} disabled={busy}
                    aria-pressed={selected === root}
                    onClick={() => setSelected(root)} onDoubleClick={() => void enter(root)}
                    onKeyDown={(event) => { if (event.key === "Enter") { event.preventDefault(); void enter(root); } }}>
                    <ProjectIcon name={name} icon={icon} />
                    <span className="welcome-project-text"><strong>{name}</strong><span>{path}</span></span>
                  </button>
                  <button className="welcome-project-more" type="button" aria-label={`Actions for ${name}`} aria-haspopup="menu" disabled={busy}
                    onClick={(event) => {
                      const bounds = event.currentTarget.getBoundingClientRect();
                      void showMenu(project, new LogicalPosition(bounds.left, bounds.bottom)).catch((error: unknown) => report(messageOf(error)));
                    }}>⋯</button>
                </li>;
              })}
            </ul>
          </div>)}
        </div>
      </section>
    </main>
    {newProject && <NewProject close={() => setNewProject(false)} enter={enter} />}
    {newGroup && <div className="modal-backdrop">
      <form className="trust-dialog welcome-dialog" role="dialog" aria-modal="true" aria-label="New Project Group" onSubmit={createGroup}
        onKeyDown={(event) => { if (event.key === "Escape") setNewGroup(null); }}>
        <h2>New Project Group</h2>
        <label>Group name<input autoFocus required maxLength={64} value={groupName} onChange={(event) => { setGroupName(event.target.value); setGroupError(""); }} /></label>
        {groupError && <p className="settings-field-error" role="alert">{groupError}</p>}
        <footer><button type="button" onClick={() => setNewGroup(null)}>Cancel</button><button className="primary" type="submit">Create</button></footer>
      </form>
    </div>}
    {confirmRemoval && <div className="modal-backdrop">
      <section className="trust-dialog welcome-dialog" role="alertdialog" aria-modal="true" aria-label="Remove from Recent Projects"
        onKeyDown={(event) => { if (event.key === "Escape") setConfirmRemoval(null); }}>
        <h2>Remove from Recent Projects?</h2><p>{confirmRemoval.name}</p>
        <footer>
          <button autoFocus type="button" onClick={() => setConfirmRemoval(null)}>Cancel</button>
          <button type="button" onClick={() => { remove(confirmRemoval.root); setConfirmRemoval(null); }}>Remove</button>
        </footer>
      </section>
    </div>}
  </div>;
}

function NewProject({ close, enter }: { close: () => void; enter: (path: string) => Promise<void> }) {
  const [name, setName] = useState("");
  const [parent, setParent] = useState("");
  const [language, setLanguage] = useState<"c" | "cpp">("cpp");
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState("");
  async function chooseParent() {
    try {
      const path = await open({ directory: true, title: "Choose a parent folder" });
      if (typeof path === "string") setParent(path);
    } catch (error) { setProblem(messageOf(error)); }
  }
  async function submit(event: FormEvent) {
    event.preventDefault();
    if (busy || !name.trim() || !parent) return;
    setBusy(true);
    setProblem("");
    try {
      const root = await api.createProject(parent, name, language);
      close();
      await enter(root);
    } catch (error) { setProblem(messageOf(error)); }
    finally { setBusy(false); }
  }
  return <div className="modal-backdrop">
    <form className="trust-dialog welcome-dialog" role="dialog" aria-modal="true" aria-label="New CMake Project" onSubmit={(event) => void submit(event)}
      onKeyDown={(event) => { if (event.key === "Escape" && !busy) close(); }}>
      <h2>New CMake Project</h2>
      <label>Project name<input autoFocus required value={name} disabled={busy} onChange={(event) => setName(event.target.value)} /></label>
      <label>Language<select value={language} disabled={busy} onChange={(event) => setLanguage(event.target.value === "c" ? "c" : "cpp")}>
        <option value="cpp">C++</option><option value="c">C</option>
      </select></label>
      <label>Parent folder<input value={parent} readOnly placeholder="Choose a folder" /></label>
      <button type="button" disabled={busy} onClick={() => void chooseParent()}>Choose Folder…</button>
      {problem && <p className="settings-field-error" role="alert">{problem}</p>}
      <footer>
        <button type="button" disabled={busy} onClick={close}>Cancel</button>
        <button className="primary" type="submit" disabled={busy || !parent || !name.trim()}>Create Project</button>
      </footer>
    </form>
  </div>;
}
