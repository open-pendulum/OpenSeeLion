import { useEffect, useId, useRef, useState } from "react";
import { Icon } from "./Icon";

export interface RecentProject {
  root: string;
  name: string;
  group?: string;
  icon?: string;
}

export function ProjectIcon({ name, icon }: Pick<RecentProject, "name" | "icon">) {
  if (icon) return <img className="project-icon" src={icon} alt="" />;
  const words = name.match(/[A-Z]?[a-z]+|[A-Z]+(?=[A-Z]|$)|[0-9]+|[^\p{ASCII}\s]+/gu) ?? [name];
  const initials = words.length > 1 ? words.slice(0, 2).map((word) => Array.from(word)[0]) : Array.from(name).slice(0, 2);
  let color = 0;
  for (const character of name.normalize("NFC")) color = (color * 31 + character.codePointAt(0)!) % 7;
  return <span className="project-icon" data-project-color={color} aria-hidden="true">{initials.join("").toUpperCase()}</span>;
}

const recentKey = "openseelion.recentProjects";

export function readRecentProjects(): RecentProject[] {
  try {
    const projects: unknown = JSON.parse(window.localStorage.getItem(recentKey) ?? "[]");
    if (!Array.isArray(projects)) return [];
    return projects.filter((project: unknown): project is RecentProject =>
      !!project && typeof project === "object"
      && "root" in project && typeof project.root === "string"
      && "name" in project && typeof project.name === "string"
    ).slice(0, 8).map(({ root, name, group, icon }) => ({
      root, name,
      group: typeof group === "string" ? group : undefined,
      icon: typeof icon === "string" && icon.length <= 350_000 && /^data:image\/(?:png|jpeg);base64,/.test(icon) ? icon : undefined,
    }));
  } catch {
    return [];
  }
}

export function saveRecentProjects(projects: RecentProject[]) {
  try {
    window.localStorage.setItem(recentKey, JSON.stringify(projects));
  } catch {
    // The project can still be opened when WebView storage is unavailable.
  }
}

export function ProjectMenu({ project, projects, recent, busy, choose, chooseCMake, closeProject, openRecent }: {
  project: RecentProject;
  projects: RecentProject[];
  recent: RecentProject[];
  busy: boolean;
  choose: () => void;
  chooseCMake: () => void;
  closeProject: () => void;
  openRecent: (path: string) => void;
}) {
  const [expanded, setExpanded] = useState(false);
  const menu = useId();
  const container = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (!expanded) return;
    function dismiss(event: PointerEvent) {
      if (!container.current?.contains(event.target as Node)) setExpanded(false);
    }
    document.addEventListener("pointerdown", dismiss);
    return () => document.removeEventListener("pointerdown", dismiss);
  }, [expanded]);

  const otherProjects = recent.filter(({ root }) => !projects.some((entry) => entry.root === root));
  return (
    <div className="project-picker" ref={container}
      onBlur={(event) => {
        if (event.relatedTarget && !event.currentTarget.contains(event.relatedTarget)) setExpanded(false);
      }}
      onKeyDown={(event) => {
        if (event.key === "Escape" && expanded) {
          event.stopPropagation();
          setExpanded(false);
          trigger.current?.focus();
        }
      }}>
      <button type="button" className="project-name" ref={trigger} title={`${project.name}\n${project.root}`}
        aria-expanded={expanded} aria-controls={menu} onClick={() => setExpanded(!expanded)}>
        <ProjectIcon name={project.name} icon={recent.find(({ root }) => root === project.root)?.icon} />
        <span className="project-name-label">{project.name}</span><Icon name="chevron" />
      </button>
      {expanded && <div className="project-menu" id={menu} role="group" aria-label="Projects">
        <button type="button" className="project-menu-open" disabled={busy} onClick={() => { setExpanded(false); choose(); }}>
          Open…
        </button>
        <button type="button" className="project-menu-open" onClick={() => { setExpanded(false); chooseCMake(); }}>Select CMakeLists.txt…</button>
        <button type="button" className="project-menu-open" onClick={() => { setExpanded(false); closeProject(); }}>Close Project</button>
        <div className="project-menu-section">
          <div className="project-menu-label">Open projects</div>
          {projects.map(({ root, name }) => <button type="button" key={root} className="project-menu-entry" aria-current={root === project.root ? "page" : undefined}
            onClick={() => { setExpanded(false); openRecent(root); }}><span>{name}</span><small>{root}</small></button>)}
        </div>
        {otherProjects.length > 0 && <div className="project-menu-section">
          <div className="project-menu-label">Recent projects</div>
          {otherProjects.map(({ root, name }) => <button type="button" className="project-menu-entry" key={root}
            title={root} disabled={busy} onClick={() => { setExpanded(false); openRecent(root); }}>
            <span>{name}</span><small>{root}</small>
          </button>)}
        </div>}
      </div>}
    </div>
  );
}
