import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { getChunks, MergeView, type Chunk } from "@codemirror/merge";
import { history, historyKeymap, defaultKeymap, undo, redo } from "@codemirror/commands";
import { highlightSelectionMatches } from "@codemirror/search";
import { Compartment, EditorState, RangeSetBuilder, StateField, Transaction } from "@codemirror/state";
import { Decoration, EditorView, GutterMarker, drawSelection, keymap, lineNumberMarkers, lineNumbers } from "@codemirror/view";
import { api, messageOf, type FileContents, type GitChange, type GitChangeAction, type GitCommit, type GitHunk, type GitSelection, type GitSides } from "./api";
import { canApplyChange, changeKey, ChangesTree } from "./ChangesTree";
import { cppSyntax } from "./Editor";
import { Icon } from "./Icon";

export function gitSelectionKey(selection: GitSelection) {
  return JSON.stringify([selection.mode, selection.commit, selection.path]);
}

interface GitPaneProps {
  root: string; refresh: number; selected: GitSelection | null; select: (selection: GitSelection, files: GitSelection[]) => void;
  reload: () => void;
}

function NoRepository({ root }: { root: string }) {
  return <div className="pane-message" role="status">
    <p>This project has no local Git repository.</p><code title={root}>{root}</code>
  </div>;
}

function GitFileRows({ files, selected, select }: {
  files: GitSelection[];
  selected: GitSelection | null; select: GitPaneProps["select"];
}) {
  const selectedKey = selected && gitSelectionKey(selected);
  return files.map((file) => <button className={`tree-row ${selectedKey === gitSelectionKey(file) ? "selected" : ""}`}
    type="button" key={gitSelectionKey(file)} title={file.path}
    onDoubleClick={() => select(file, files)}
    onKeyDown={(event) => { if (event.key === "Enter") { event.preventDefault(); select(file, files); } }}>
    <span className="tree-name">{file.path}</span>
  </button>);
}

function RefreshGit({ reload }: { reload: () => void }) {
  return <button className="icon-button" type="button" onClick={reload} aria-label="Refresh Git" title="Refresh Git"><Icon name="refresh" /></button>;
}

export function ChangesPane({ root, refresh, selected, select, reload, apply }: GitPaneProps & {
  apply: (action: GitChangeAction, changes: GitChange[]) => Promise<void>;
}) {
  const [changes, setChanges] = useState<GitChange[] | null>();
  const [checked, setChecked] = useState<Set<string>>(() => new Set());
  const [resetSelection, setResetSelection] = useState<GitChange[]>([]);
  const [busy, setBusy] = useState(false);
  const applying = useRef(false);
  const [problem, setProblem] = useState("");
  const [actionProblem, setActionProblem] = useState("");
  const [tracked, untracked] = useMemo(() => [
    changes?.filter(({ status }) => status !== "??") ?? [],
    changes?.filter(({ status }) => status === "??") ?? [],
  ], [changes]);
  const checkedFiles = changes?.filter((change) => checked.has(changeKey(change))) ?? [];
  const toStage = checkedFiles.filter((change) => canApplyChange("stage", change));
  const toUnstage = checkedFiles.filter((change) => canApplyChange("unstage", change));
  const resettable = checkedFiles.filter((change) => canApplyChange("reset", change));
  const navigationFiles = useMemo(() => (changes ?? []).flatMap<GitSelection>((change) => {
    const files: GitSelection[] = [];
    if (canApplyChange("stage", change)) files.push({ path: change.path, mode: "working" });
    if (canApplyChange("unstage", change)) files.push({ path: change.path, mode: "staged" });
    return files;
  }), [changes]);
  useEffect(() => {
    let active = true;
    void api.gitChanges(root).then((result) => {
      if (active) { setChanges(result); setProblem(""); }
    }).catch((error: unknown) => { if (active) setProblem(messageOf(error)); });
    return () => { active = false; };
  }, [root, refresh]);

  function toggle(files: GitChange[], enabled: boolean) {
    setChecked((current) => {
      const next = new Set(current);
      for (const file of files) {
        const key = changeKey(file);
        if (enabled) next.add(key);
        else next.delete(key);
      }
      return next;
    });
  }

  async function run(action: GitChangeAction, selectedFiles: GitChange[]) {
    if (applying.current || !selectedFiles.length) return;
    applying.current = true;
    setBusy(true);
    setActionProblem("");
    try {
      await apply(action, selectedFiles);
      toggle(selectedFiles, false);
      setResetSelection([]);
    } catch (error) {
      setActionProblem(messageOf(error));
    } finally {
      applying.current = false;
      setBusy(false);
    }
  }

  const tree = { checked, toggle, selected, preview: (file: GitSelection) => select(file, navigationFiles), busy };
  return <aside className="project-pane" aria-label="Changes">
    <div className="pane-title git-pane-heading"><span>Changes</span><RefreshGit reload={reload} /></div>
    {changes && <div className="change-actions" role="group" aria-label="Actions for selected files">
      <button type="button" disabled={busy || !toStage.length} title="Stage selected working tree changes"
        onClick={() => void run("stage", toStage)}>Stage</button>
      <button type="button" disabled={busy || !toUnstage.length} title="Unstage selected files"
        onClick={() => void run("unstage", toUnstage)}>Unstage</button>
      <button type="button" disabled={busy || !resettable.length} title="Restore selected tracked files from the Git index"
        onClick={() => { setActionProblem(""); setResetSelection(resettable); }}>Reset…</button>
    </div>}
    {actionProblem && !resetSelection.length && <p className="tree-error" role="alert">{actionProblem}</p>}
    <div className="tree-scroll">
      {problem ? <p className="tree-error" role="alert">{problem}</p>
        : changes === null ? <NoRepository root={root} />
        : changes === undefined ? <p className="pane-message" role="status">Reading Git changes…</p>
        : !changes.length ? <p className="pane-message" role="status">No local changes.</p>
        : <><ChangesTree label="Tracked changes" files={tracked} {...tree} />
          <ChangesTree label="Untracked files" files={untracked} {...tree} /></>}
    </div>
    {!!resetSelection.length && <div className="modal-backdrop" onKeyDown={(event) => {
      if (event.key === "Escape" && !busy) { event.stopPropagation(); setResetSelection([]); }
    }}>
      <section className="trust-dialog changes-reset" role="alertdialog" aria-modal="true" aria-label="Reset working tree changes">
        <h2>Reset working tree changes?</h2>
        <p>Restore the selected files from the Git index and discard their unstaged edits.</p>
        <ul>{resetSelection.map(({ path }) => <li key={path}>{path}</li>)}</ul>
        {actionProblem && <p className="tree-error" role="alert">{actionProblem}</p>}
        <footer><button type="button" autoFocus disabled={busy} onClick={() => setResetSelection([])}>Cancel</button>
          <button type="button" className="stop" disabled={busy} onClick={() => void run("reset", resetSelection)}>Reset files</button></footer>
      </section>
    </div>}
  </aside>;
}

export function GitHistoryPane({ root, refresh, selected, select, reload, close }: GitPaneProps & { close: () => void }) {
  const [commits, setCommits] = useState<GitCommit[] | null>();
  const [preferredCommit, setPreferredCommit] = useState("");
  const [details, setDetails] = useState<{ commit: string; files: GitSelection[] } | { commit: string; problem: string }>();
  const [problem, setProblem] = useState("");
  const commit = commits?.find(({ id }) => id === preferredCommit)?.id ?? commits?.[0]?.id;
  const selectedDetails = details?.commit === commit ? details : undefined;
  useEffect(() => {
    let active = true;
    void api.gitHistory(root).then((result) => {
      if (!active) return;
      setCommits(result);
      setProblem("");
    }).catch((error: unknown) => { if (active) setProblem(messageOf(error)); });
    return () => { active = false; };
  }, [root, refresh]);
  useEffect(() => {
    if (!commit) return;
    let active = true;
    void api.gitCommitFiles(root, commit).then((paths) => {
      if (active) setDetails({ commit, files: paths.map((path) => ({ path, commit, mode: "history" })) });
    }).catch((error: unknown) => { if (active) setDetails({ commit, problem: messageOf(error) }); });
    return () => { active = false; };
  }, [commit, root, refresh]);

  return <section className="dock git-history" aria-label="Git History">
    <div className="dock-toolbar git-pane-heading">
      <strong>Git History</strong><RefreshGit reload={reload} />
      <button type="button" aria-label="Hide Git History" onClick={close}>−</button>
    </div>
    {problem ? <p className="tree-error" role="alert">{problem}</p>
      : commits === null ? <NoRepository root={root} />
      : commits === undefined ? <p className="pane-message" role="status">Reading Git history…</p>
      : !commits.length ? <p className="pane-message" role="status">No commits for this project.</p>
      : <div className="git-history-columns">
        <div className="tree-scroll git-history-commits" aria-label="Commits">
          {commits.map((entry) => <button type="button" key={entry.id}
            className={`tree-row ${commit === entry.id ? "selected" : ""}`} title={entry.summary}
            aria-pressed={commit === entry.id}
            onClick={() => setPreferredCommit(entry.id)}
          ><span className="tree-name">{entry.summary}</span><small>{entry.author}</small></button>)}
        </div>
        <div className="tree-scroll" aria-label="Files in selected commit">
          {!selectedDetails ? <p className="pane-message" role="status">Reading commit files…</p>
            : "problem" in selectedDetails ? <p className="tree-error" role="alert">{selectedDetails.problem}</p>
            : selectedDetails.files.length ? <GitFileRows files={selectedDetails.files} selected={selected} select={select} />
            : <p className="pane-message" role="status">No project files in this commit.</p>}
        </div>
      </div>}
  </section>;
}

const diffColors = ["added", "removed", "modified"].map((kind) => {
  const className = `diff-${kind}`;
  return {
    line: Decoration.line({ class: className }),
    gutter: new class extends GutterMarker { readonly elementClass = className; }(),
  };
});

function diffMarkers(state: EditorState) {
  const lines = new RangeSetBuilder<Decoration>();
  const gutters = new RangeSetBuilder<GutterMarker>();
  const info = getChunks(state);
  if (info?.side) {
    for (const chunk of info.chunks) {
      const kind = chunk.fromA === chunk.toA ? 0 : chunk.fromB === chunk.toB ? 1 : 2;
      const [from, to] = info.side === "a" ? [chunk.fromA, chunk.toA] : [chunk.fromB, chunk.toB];
      for (let position = from; position < to && position <= state.doc.length;) {
        lines.add(position, position, diffColors[kind].line);
        gutters.add(position, position, diffColors[kind].gutter);
        position = state.doc.lineAt(position).to + 1;
      }
    }
  }
  return { lines: lines.finish(), gutters: gutters.finish() };
}

const diffPresentation = StateField.define({
  create: diffMarkers,
  update(value, { state, startState }) {
    return getChunks(state)?.chunks === getChunks(startState)?.chunks ? value : diffMarkers(state);
  },
  provide: (field) => [EditorView.decorations.from(field, (value) => value.lines), lineNumberMarkers.from(field, (value) => value.gutters)],
});

function stagingHunk(view: MergeView, chunk: Chunk): GitHunk {
  const first = chunk.changes[0];
  const last = chunk.changes[chunk.changes.length - 1];
  const normalize = (text: string) => text.replace(/\r\n?/g, "\n");
  const encoder = new TextEncoder();
  const offset = (doc: string, position: number) => encoder.encode(normalize(doc.slice(0, position))).length;
  const index = view.a.state.doc.toString();
  const working = view.b.state.doc.toString();
  return {
    indexText: normalize(index), workingText: normalize(working),
    indexRange: [offset(index, chunk.fromA + first.fromA), offset(index, chunk.fromA + last.toA)],
    workingRange: [offset(working, chunk.fromB + first.fromB), offset(working, chunk.fromB + last.toB)],
  };
}

export function GitComparison({ root, selection, refresh, working, stage, change, blur, compose, previous, next, initialEdge, close }: {
  root: string; selection: GitSelection; refresh: number; working?: FileContents;
  stage: (hunk: GitHunk) => Promise<void>;
  change: (contents: string) => void; blur: () => void; compose: (active: boolean) => void;
  previous?: (goToChange?: boolean) => void; next?: (goToChange?: boolean) => void;
  initialEdge?: "first" | "last"; close: () => void;
}) {
  const [sides, setSides] = useState<GitSides | null>(null);
  const [problem, setProblem] = useState("");
  const [stageProblem, setStageProblem] = useState("");
  const [chunk, setChunk] = useState(-1);
  const [count, setCount] = useState(0);
  const host = useRef<HTMLDivElement>(null);
  const merge = useRef<MergeView>(null);
  const staging = useRef(false);
  const callbacks = useRef({ change, blur, compose, working, stage });
  callbacks.current = { change, blur, compose, working, stage };
  const selectionKey = gitSelectionKey(selection);
  const left = sides?.left;
  const editable = !!working && !working.readOnly && !!sides?.editable;
  const canStage = !!working && !!sides?.canStageHunks;
  const right = working?.contents ?? sides?.right ?? "";
  const initialRight = useRef(right);
  initialRight.current = right;

  useEffect(() => {
    let active = true;
    void api.gitSides(root, selection).then((result) => {
      if (active) { setSides(result); setProblem(""); }
    }).catch((error: unknown) => { if (active) setProblem(messageOf(error)); });
    return () => { active = false; };
  }, [root, selectionKey, refresh]);

  useLayoutEffect(() => {
    const node = host.current;
    if (!node || left === undefined) return;
    const gate = new Compartment();
    const basics = [lineNumbers(), diffPresentation, drawSelection(), highlightSelectionMatches({ highlightWordAroundCursor: true }), cppSyntax(selection.path)];
    const live = !!callbacks.current.working && editable;
    let syncingScroll = false;
    let disposed = false;
    const view = new MergeView({
      parent: node, highlightChanges: true, gutter: false,
      ...(live || canStage ? {
        revertControls: "a-to-b" as const,
        renderRevertControl() {
          const controls = document.createElement("div");
          controls.className = "diff-chunk-actions";
          if (live) {
            const restore = document.createElement("button");
            restore.type = "button";
            restore.className = "diff-restore";
            restore.title = "Restore this change from the Git snapshot";
            restore.setAttribute("aria-label", restore.title);
            restore.addEventListener("click", (event) => {
              if (event.detail === 0) restore.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true }));
            });
            controls.append(restore);
          }
          if (canStage) {
            const stageButton = document.createElement("button");
            stageButton.type = "button";
            stageButton.className = "diff-stage";
            stageButton.title = "Stage this change";
            stageButton.setAttribute("aria-label", stageButton.title);
            stageButton.disabled = staging.current;
            stageButton.addEventListener("mousedown", (event) => event.stopPropagation());
            stageButton.addEventListener("click", async () => {
              const current = merge.current;
              const selected = current?.chunks[Number(controls.dataset.chunk)];
              if (staging.current || !current || !selected) return;
              staging.current = true;
              for (const button of node.querySelectorAll<HTMLButtonElement>(".diff-stage")) button.disabled = true;
              setStageProblem("");
              try {
                await callbacks.current.stage(stagingHunk(current, selected));
              } catch (error) {
                setStageProblem(messageOf(error));
              } finally {
                staging.current = false;
                for (const button of node.querySelectorAll<HTMLButtonElement>(".diff-stage")) button.disabled = false;
              }
            });
            controls.append(stageButton);
          }
          return controls;
        },
      } : {}),
      a: { doc: left, extensions: [...basics, EditorState.readOnly.of(true), EditorView.contentAttributes.of({ "aria-label": "Git snapshot" })] },
      b: { doc: initialRight.current, extensions: [...basics, history(), keymap.of([...defaultKeymap, ...historyKeymap]),
        EditorState.lineSeparator.of(initialRight.current.includes("\r\n") ? "\r\n" : "\n"),
        gate.of(EditorState.readOnly.of(true)),
        EditorView.contentAttributes.of({ "aria-label": live ? "Working tree" : "Git comparison" }),
        EditorView.domEventHandlers({
          dblclick(_event, editor) {
            if (live && editor.state.readOnly) editor.dispatch({ effects: gate.reconfigure(EditorState.readOnly.of(false)) });
          },
          blur() { if (live) callbacks.current.blur(); },
          compositionstart() { if (live) callbacks.current.compose(true); },
          compositionend() { if (live) requestAnimationFrame(() => callbacks.current.compose(false)); },
        }),
        EditorView.updateListener.of((update) => {
          if (live && update.docChanged && !update.transactions.some((transaction) => transaction.annotation(Transaction.addToHistory) === false)) {
            callbacks.current.change(update.state.sliceDoc());
          }
          if (update.docChanged) requestAnimationFrame(() => { if (!disposed) setCount(view.chunks.length); });
        }),
      ] },
    });
    merge.current = view;
    setChunk(-1);
    setCount(view.chunks.length);
    if (initialEdge && view.chunks.length) {
      const edge = initialEdge === "first" ? 0 : view.chunks.length - 1;
      requestAnimationFrame(() => { if (!disposed) showChunk(view, edge); });
    }
    function synchronize(event: Event) {
      if (syncingScroll) return;
      const source = event.currentTarget as HTMLElement;
      const dest = source === view.a.scrollDOM ? view.b.scrollDOM : view.a.scrollDOM;
      const next = Math.min(source.scrollLeft, dest.scrollWidth - dest.clientWidth);
      if (dest.scrollLeft === next) return;
      syncingScroll = true;
      dest.scrollLeft = next;
      requestAnimationFrame(() => { syncingScroll = false; });
    }
    view.a.scrollDOM.addEventListener("scroll", synchronize);
    view.b.scrollDOM.addEventListener("scroll", synchronize);
    return () => {
      disposed = true;
      view.a.scrollDOM.removeEventListener("scroll", synchronize);
      view.b.scrollDOM.removeEventListener("scroll", synchronize);
      view.destroy();
      merge.current = null;
    };
  }, [left, editable, canStage, selectionKey, initialEdge]);

  useEffect(() => {
    const view = merge.current?.b;
    if (view && view.state.sliceDoc() !== right) {
      view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: right }, annotations: Transaction.addToHistory.of(false) });
    }
  }, [right]);

  function move(direction: number) {
    const view = merge.current;
    if (!view) return;
    const target = chunk === -1 ? direction < 0 ? view.chunks.length - 1 : 0 : chunk + direction;
    if (target < 0 || target >= view.chunks.length) {
      (direction < 0 ? previous : next)?.(true);
      return;
    }
    showChunk(view, target);
  }

  function showChunk(view: MergeView, target: number) {
    setChunk(target);
    const anchor = Math.min(view.chunks[target].fromB, view.b.state.doc.length);
    view.b.dispatch({ selection: { anchor }, effects: EditorView.scrollIntoView(anchor, { y: "center" }) });
    view.b.focus();
  }
  return <section className="diff-preview" aria-label="Git diff">
    <header className="diff-heading"><span title={selection.path}>{selection.path} · {selection.mode}</span>
      <div className="diff-controls">
        <button title="Previous file" disabled={!previous} onClick={() => previous?.()}>←</button>
        <button title="Previous change" disabled={!previous && (!count || chunk === 0)} onClick={() => move(-1)}>↑</button>
        <button title="Next change" disabled={!next && (!count || chunk >= count - 1)} onClick={() => move(1)}>↓</button>
        <button title="Next file" disabled={!next} onClick={() => next?.()}>→</button>
        {editable && <><button title="Undo" onClick={() => { if (merge.current) undo(merge.current.b); }}>↶</button>
          <button title="Redo" onClick={() => { if (merge.current) redo(merge.current.b); }}>↷</button></>}
        <button aria-label="Close diff" onClick={close}>×</button>
      </div>
    </header>
    {(problem || stageProblem) && <p className="tree-error" role="alert">{problem || stageProblem}</p>}
    {sides && <div className="diff-column-label">
      <span>{selection.mode === "staged" ? "HEAD" : sides.canStageHunks ? "Git index" : "Git snapshot"}</span>
      <span>{selection.mode === "working" ? editable ? "Working tree · double-click to edit" : "Working tree"
        : selection.mode === "staged" ? "Git index" : "Git snapshot"}</span>
    </div>}
    <div className="git-comparison" data-can-stage={canStage || undefined} ref={host} />
  </section>;
}
