import { useMemo, useState } from "react";
import { basename, type GitChange, type GitChangeAction, type GitSelection } from "./api";
import { Icon } from "./Icon";
import { FileMark } from "./panels";

export const changeKey = ({ path, status }: GitChange) => JSON.stringify([path, status === "??"]);

function isConflict(status: string): boolean {
  return status.includes("U") || status === "AA" || status === "DD";
}

export function canApplyChange(action: GitChangeAction, { status }: GitChange): boolean {
  if (action === "stage") return status[1] !== " ";
  if (status === "??" || isConflict(status)) return false;
  if (action === "unstage") return status[0] !== " ";
  return status[0] !== "D" && ["M", "D", "T"].includes(status[1]);
}

interface Directory {
  directories: Map<string, Directory>;
  files: GitChange[];
  members: GitChange[];
}

function directory(): Directory {
  return { directories: new Map(), files: [], members: [] };
}

function arrange(files: GitChange[]) {
  const tree = directory();
  for (const file of files) {
    const parents = file.path.split("/").slice(0, -1);
    let node = tree;
    node.members.push(file);
    for (const name of parents) {
      let child = node.directories.get(name);
      if (!child) {
        child = directory();
        node.directories.set(name, child);
      }
      node = child;
      node.members.push(file);
    }
    node.files.push(file);
  }
  return tree;
}

interface Selection {
  checked: ReadonlySet<string>;
  toggle: (files: GitChange[], checked: boolean) => void;
  selected: GitSelection | null;
  preview: (file: GitSelection) => void;
  busy: boolean;
}

function Check({ files, name, checked, toggle, busy }: Pick<Selection, "checked" | "toggle" | "busy"> & {
  files: GitChange[];
  name: string;
}) {
  const count = files.filter((file) => checked.has(changeKey(file))).length;
  return <input type="checkbox" className="change-checkbox" aria-label={name}
    ref={(input) => { if (input) input.indeterminate = count > 0 && count < files.length; }}
    checked={count > 0 && count === files.length} disabled={busy || !files.length}
    onChange={(event) => toggle(files, event.target.checked)} />;
}

export function ChangesTree({ files, label, ...selection }: Selection & { files: GitChange[]; label: string }) {
  const tree = useMemo(() => arrange(files), [files]);
  return <section className="changes-section" aria-label={label}>
    <ChangeFolder title={label} node={tree} selection={selection} top />
  </section>;
}

function ChangeFolder({ title, node, selection, top = false }: {
  title: string; node: Directory; selection: Selection; top?: boolean;
}) {
  const [expanded, setExpanded] = useState(top);
  return <>
    <div className={`change-row ${top ? "change-group" : ""}`}>
      <Check {...selection} files={node.members} name={`Select all in ${title}`} />
      <button type="button" className="change-row-main" title={title} aria-expanded={expanded}
        onClick={() => setExpanded(!expanded)}>
        <span className="disclosure" aria-hidden="true"><Icon name="chevron" /></span>
        {!top && <span className="folder-mark" aria-hidden="true"><Icon name="project" /></span>}
        <span className="tree-name">{title}</span><small>{node.members.length}</small>
      </button>
    </div>
    {expanded && <ul className="change-tree">
      {[...node.directories].sort(([left], [right]) => left.localeCompare(right)).map(([name, child]) => <li key={name}>
        <ChangeFolder title={name} node={child} selection={selection} />
      </li>)}
      {[...node.files].sort((left, right) => left.path.localeCompare(right.path)).map((file) => (
        <li key={changeKey(file)}><ChangeFile file={file} selection={selection} /></li>
      ))}
    </ul>}
  </>;
}

function ChangeFile({ file, selection }: { file: GitChange; selection: Selection }) {
  const { path, status } = file;
  const staged = canApplyChange("unstage", file);
  const working = canApplyChange("stage", file);
  const active = selection.selected?.path === path && selection.selected.mode !== "history";
  const name = basename(path);
  const diff = () => selection.preview({ path, mode: working ? "working" : "staged" });
  return <div className="change-row" data-active={active || undefined}>
    <Check {...selection} files={[file]} name={`Select ${path}`} />
    <button type="button" className="change-row-main" title={path} disabled={selection.busy}
      onDoubleClick={diff} onKeyDown={(event) => { if (event.key === "Enter") { event.preventDefault(); diff(); } }}>
      <span className="disclosure" aria-hidden="true" />
      <FileMark name={name} /><span className="tree-name">{name}</span>
      {!staged || !working ? <small>{status.trim()}</small> : null}
    </button>
    {staged && working && <button type="button" className="staged-diff" title="Show staged diff"
      aria-label={`Show staged diff for ${path}`} disabled={selection.busy}
      onClick={() => selection.preview({ path, mode: "staged" })}>S</button>}
  </div>;
}
