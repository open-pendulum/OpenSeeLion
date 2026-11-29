import { useEffect, useState } from "react";
import { api, basename, messageOf, relative } from "./api";

interface SearchAction {
  id?: string;
  label: string;
  run: () => void;
  detail?: string;
  disabled?: boolean;
}

export function Search({ root, recent, actions, filesOnly, close, openFile }: {
  root: string; recent: string[]; actions: SearchAction[]; filesOnly: boolean;
  close: () => void; openFile: (path: string) => void;
}) {
  const [query, setQuery] = useState("");
  const [selection, setSelection] = useState(0);
  const [files, setFiles] = useState<string[]>([]);
  const [problem, setProblem] = useState("");
  const term = query.trim();
  useEffect(() => {
    if (!term) return;
    let stale = false;
    const timer = window.setTimeout(() => {
      void api.findFiles(root, term).then((paths) => {
        if (!stale) { setFiles(paths); setProblem(""); }
      }).catch((error: unknown) => { if (!stale) setProblem(messageOf(error)); });
    }, 130);
    return () => { stale = true; window.clearTimeout(timer); };
  }, [term, root]);
  const results: SearchAction[] = [
    ...(!filesOnly && term ? actions.filter(({ label, disabled }) => !disabled && label.toLowerCase().includes(term.toLowerCase())) : []),
    ...(term ? files : recent).map((path) => ({
      label: basename(path), detail: relative(root, path), run: () => openFile(path),
    })),
  ];
  const current = Math.min(selection, Math.max(results.length - 1, 0));

  function choose(index: number) {
    const selected = results[index];
    if (selected) {
      close();
      selected.run();
    }
  }

  return <div className="modal-backdrop" onMouseDown={(event) => { if (event.target === event.currentTarget) close(); }}>
    <section className="search-dialog" role="dialog" aria-modal="true" aria-label={filesOnly ? "Go to File" : "Search Everywhere"}>
      <input autoFocus value={query} placeholder={filesOnly ? "Find a project file" : "Search files and actions"}
        aria-label="Search query" onChange={(event) => { setQuery(event.target.value); setSelection(0); setFiles([]); }}
        onKeyDown={(event) => {
          if (event.key === "Escape") close();
          else if (event.key === "ArrowDown") setSelection(Math.max(0, Math.min(current + 1, results.length - 1)));
          else if (event.key === "ArrowUp") setSelection(Math.max(0, current - 1));
          else if (event.key === "Enter") choose(current);
          else return;
          event.preventDefault();
        }} />
      <div className="search-results" role="listbox">
        {results.map((item, index) => <button key={item.id ?? `${item.label}:${item.detail ?? ""}`}
          role="option" aria-selected={index === current} type="button"
          ref={index === current ? (node) => { node?.scrollIntoView({ block: "nearest" }); } : undefined}
          onMouseDown={(event) => event.preventDefault()} onClick={() => choose(index)}>
          <span>{item.label}</span>{item.detail && <small>{item.detail}</small>}
        </button>)}
        {!results.length && <p>{problem || (term ? "No matching files or actions." : "No recent files.")}</p>}
      </div>
    </section>
  </div>;
}
