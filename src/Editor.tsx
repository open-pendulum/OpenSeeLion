import { forwardRef, useImperativeHandle, useLayoutEffect, useRef } from "react";
import { copyLineDown, defaultKeymap, history, historyKeymap, indentWithTab } from "@codemirror/commands";
import { cpp } from "@codemirror/lang-cpp";
import { bracketMatching, foldGutter, HighlightStyle, indentOnInput, syntaxHighlighting } from "@codemirror/language";
import { highlightSelectionMatches, search, searchKeymap } from "@codemirror/search";
import { Compartment, EditorState, RangeSet, StateEffect, StateField, type Range } from "@codemirror/state";
import {
  Decoration, EditorView, drawSelection, highlightActiveLine, highlightActiveLineGutter,
  gutter, GutterMarker, keymap, lineNumbers, WidgetType, type DecorationSet,
} from "@codemirror/view";
import { tags } from "@lezer/highlight";
import { isCpp, type Attribution, type LanguageKind, type PreviewPosition, type SemanticToken } from "./api";

interface Props {
  path: string;
  contents: string;
  readOnly: boolean;
  initial: PreviewPosition;
  scrollTop: number;
  onChange: (contents: string) => void;
  onPosition: (position: PreviewPosition, scrollTop: number) => void;
  onDefinition: (position: PreviewPosition) => void;
  onNavigate: (kind: Exclude<LanguageKind, "semantic">, position: PreviewPosition) => void;
  onComposition: (composing: boolean) => void;
  onBlur: () => void;
  attribution: Attribution[];
  breakpoints: number[];
  debugLine?: number;
  onBreakpoint: (line: number) => void;
}

export interface EditorHandle {
  navigate: (position: PreviewPosition) => void;
  position: () => PreviewPosition;
  applyTokens: (tokens: SemanticToken[]) => void;
}

const putTokens = StateEffect.define<DecorationSet>();
const putLink = StateEffect.define<DecorationSet>();
const setBreakpoints = StateEffect.define<{ lines: number[]; current?: number }>();
const setAttribution = StateEffect.define<Attribution[]>();
const setRelatedSymbols = StateEffect.define<RangeSet<GutterMarker>>();

const relatedSymbols = StateField.define<RangeSet<GutterMarker>>({
  create: () => RangeSet.empty,
  update: (current, transaction) => transaction.effects.find((effect) => effect.is(setRelatedSymbols))?.value
    ?? (transaction.docChanged ? RangeSet.empty : current),
});

class RelatedSymbol extends GutterMarker {
  constructor(readonly token: SemanticToken, readonly open: Props["onNavigate"]) { super(); }
  eq(other: RelatedSymbol) {
    return this.token.line === other.token.line && this.token.column === other.token.column &&
      this.token.definition === other.token.definition && this.token.virtual_method === other.token.virtual_method;
  }
  toDOM() {
    const group = document.createElement("span");
    for (const [symbol, label, kind] of [
      this.token.definition ? ["←", "Go to declaration", "declaration"] : ["→", "Go to definition", "definition"],
      ...(this.token.virtual_method ? [["↓", "Go to derived override", "implementation"]] : []),
    ]) {
      const button = document.createElement("button");
      button.type = "button";
      button.textContent = symbol;
      button.title = label;
      button.setAttribute("aria-label", label);
      button.addEventListener("mousedown", (event) => event.preventDefault());
      button.addEventListener("click", () => this.open(kind as Exclude<LanguageKind, "semantic">, this.token));
      group.append(button);
    }
    return group;
  }
}

class Dot extends GutterMarker {
  constructor(readonly className: string) { super(); }
  eq(other: Dot) { return this.className === other.className; }
  toDOM() {
    const node = document.createElement("span");
    node.className = this.className;
    return node;
  }
}

class LineNote extends WidgetType {
  constructor(readonly note: string) { super(); }
  eq(other: LineNote) { return this.note === other.note; }
  toDOM() {
    const node = document.createElement("span");
    node.className = "git-line-note";
    node.textContent = this.note;
    return node;
  }
}

const breakpointState = StateField.define<{ markers: RangeSet<GutterMarker>; selected: DecorationSet }>({
  create: () => ({ markers: RangeSet.empty, selected: Decoration.none }),
  update(current, tr) {
    const update = tr.effects.find((effect) => effect.is(setBreakpoints));
    if (!update) return tr.docChanged ? { markers: current.markers.map(tr.changes), selected: current.selected.map(tr.changes) } : current;
    const doc = tr.state.doc;
    const markers = update.value.lines.filter((line) => line >= 0 && line < doc.lines)
      .map((line) => new Dot("breakpoint-dot").range(doc.line(line + 1).from));
    const active = update.value.current;
    const selected = active !== undefined && active < doc.lines
      ? Decoration.set([Decoration.line({ class: "debug-current-line" }).range(doc.line(active + 1).from)]) : Decoration.none;
    return { markers: RangeSet.of(markers, true), selected };
  },
  provide: (field) => EditorView.decorations.from(field, (value) => value.selected),
});

const blameState = StateField.define<{ entries: Attribution[]; markers: RangeSet<GutterMarker>; note: DecorationSet }>({
  create: () => ({ entries: [], markers: RangeSet.empty, note: Decoration.none }),
  update(current, tr) {
    const changed = tr.effects.find((effect) => effect.is(setAttribution));
    if (!changed && !tr.docChanged && !tr.selection) return current;
    const entries = changed?.value ?? (tr.docChanged ? [] : current.entries);
    const doc = tr.state.doc;
    const markers = changed || tr.docChanged ? RangeSet.of(entries.filter((entry) => entry.uncommitted && entry.line < doc.lines)
      .map(({ line }) => new Dot("git-line-changed").range(doc.line(line + 1).from)), true) : current.markers;
    const line = doc.lineAt(tr.state.selection.main.head);
    const entry = entries[line.number - 1];
    const note = entry ? Decoration.set([Decoration.widget({
      widget: new LineNote(entry.uncommitted ? "You · Uncommitted changes" :
        `${entry.author} · ${new Date(entry.time * 1000).toLocaleString()} · ${entry.summary}`),
      side: 1,
    }).range(line.to)]) : Decoration.none;
    return { entries, markers, note };
  },
  provide: (field) => EditorView.decorations.from(field, (value) => value.note),
});
const hoverLink = StateField.define<DecorationSet>({
  create: () => Decoration.none,
  update: (current, transaction) => transaction.effects.find((effect) => effect.is(putLink))?.value
    ?? (transaction.docChanged ? Decoration.none : current),
  provide: (field) => EditorView.decorations.from(field),
});
const semantic = StateField.define<DecorationSet>({
  create: () => Decoration.none,
  update: (current, transaction) => {
    let next = transaction.docChanged ? Decoration.none : current;
    for (const effect of transaction.effects) {
      if (effect.is(putTokens)) next = effect.value;
    }
    return next;
  },
  provide: (field) => EditorView.decorations.from(field),
});

const syntax = HighlightStyle.define([
  { tag: [tags.keyword, tags.controlKeyword, tags.operatorKeyword], class: "token-keyword" },
  { tag: [tags.comment, tags.lineComment, tags.blockComment], class: "token-comment" },
  { tag: [tags.string, tags.character, tags.regexp], class: "token-string" },
  { tag: [tags.number, tags.bool, tags.null], class: "token-number" },
  { tag: [tags.typeName, tags.className], class: "token-type" },
  { tag: [tags.meta, tags.processingInstruction], class: "token-macro" },
  { tag: tags.operator, class: "token-operator" },
]);

export function cppSyntax(path: string) {
  return isCpp(path) ? [cpp(), syntaxHighlighting(syntax)] : [];
}

const semanticClass: Record<string, string> = {
  namespace: "token-namespace",
  type: "token-type",
  class: "token-type",
  enum: "token-type",
  interface: "token-type",
  struct: "token-type",
  typeParameter: "token-type",
  parameter: "token-parameter",
  variable: "token-variable",
  property: "token-property",
  enumMember: "token-number",
  function: "token-function",
  method: "token-function",
  macro: "token-macro",
  comment: "token-comment",
  inactiveCode: "token-inactive",
};

function positionAt(view: EditorView, index = view.state.selection.main.head): PreviewPosition {
  const line = view.state.doc.lineAt(index);
  return { line: line.number - 1, column: index - line.from };
}

function offset(state: EditorState, position: PreviewPosition): number {
  const line = state.doc.line(Math.min(position.line + 1, state.doc.lines));
  return Math.min(line.from + position.column, line.to);
}

export const Editor = forwardRef<EditorHandle, Props>(function Editor(props, ref) {
  const host = useRef<HTMLDivElement>(null);
  const view = useRef<EditorView>(null);
  const callbacks = useRef(props);
  callbacks.current = props;
  const editable = useRef(new Compartment());

  useImperativeHandle(ref, () => ({
    navigate(position) {
      const editor = view.current;
      if (!editor) return;
      const anchor = offset(editor.state, position);
      editor.dispatch({ selection: { anchor }, effects: EditorView.scrollIntoView(anchor, position.height === undefined
        ? { y: "center" }
        : { y: "start", yMargin: Math.max(0, Math.min(position.height, editor.scrollDOM.clientHeight - editor.defaultLineHeight)) }) });
      editor.focus();
    },
    position() {
      const editor = view.current;
      if (!editor) return { line: 0, column: 0 };
      const coordinates = editor.coordsAtPos(editor.state.selection.main.head);
      return { ...positionAt(editor), height: coordinates ? coordinates.top - editor.scrollDOM.getBoundingClientRect().top : undefined };
    },
    applyTokens(tokens) {
      const editor = view.current;
      if (!editor) return;
      const doc = editor.state.doc;
      const ranges: Range<Decoration>[] = [];
      const links: Range<GutterMarker>[] = [];
      for (const token of tokens) {
        const className = semanticClass[token.kind];
        if (!className || token.length === 0 || token.line >= doc.lines) continue;
        const line = doc.line(token.line + 1);
        const from = line.from + token.column;
        if (from >= line.to) continue;
        ranges.push(Decoration.mark({ class: className }).range(from, Math.min(from + token.length, line.to)));
        if (token.declaration && (token.kind === "function" || token.kind === "method")) {
          links.push(new RelatedSymbol(token, (kind, position) => callbacks.current.onNavigate(kind, position)).range(line.from));
        }
      }
      editor.dispatch({ effects: [putTokens.of(Decoration.set(ranges, true)), setRelatedSymbols.of(RangeSet.of(links, true))] });
    },
  }), []);

  useLayoutEffect(() => {
    if (!host.current) return;
    const initial = callbacks.current;
    let pointer: { x: number; y: number } | null = null;
    let commandDown = false;
    function drawLink(editor: EditorView) {
      const index = commandDown && pointer ? editor.posAtCoords(pointer) : null;
      const word = index === null || !isCpp(initial.path) ? null : editor.state.wordAt(index);
      const ranges = word ? [Decoration.mark({ class: "navigation-link" }).range(word.from, word.to)] : [];
      editor.dispatch({ effects: putLink.of(Decoration.set(ranges)) });
    }
    function commandKey(event: KeyboardEvent) {
      if (event.key !== "Meta" || !view.current) return;
      commandDown = event.type === "keydown";
      drawLink(view.current);
    }
    const editor = new EditorView({
      parent: host.current,
      state: EditorState.create({
        doc: initial.contents,
        extensions: [
          lineNumbers(), highlightActiveLineGutter(), highlightActiveLine(), history(), drawSelection(),
          bracketMatching(), foldGutter(), indentOnInput(), highlightSelectionMatches({ highlightWordAroundCursor: true }), search(),
          keymap.of([{ key: "Mod-d", run: (view) => {
            if (view.state.readOnly) return false;
            const selection = view.state.selection.main;
            if (selection.empty) return copyLineDown(view);
            const text = view.state.sliceDoc(selection.from, selection.to);
            view.dispatch({ changes: { from: selection.to, insert: text }, selection: { anchor: selection.to, head: selection.to + text.length } });
            return true;
          } }, ...defaultKeymap, ...historyKeymap, ...searchKeymap, indentWithTab]),
          editable.current.of(EditorState.readOnly.of(initial.readOnly)),
          EditorState.lineSeparator.of(initial.contents.includes("\r\n") ? "\r\n" : "\n"),
          EditorView.contentAttributes.of({ "aria-label": basenameForEditor(initial.path), spellcheck: "false" }),
          semantic, hoverLink, blameState, breakpointState, relatedSymbols,
          gutter({ class: "cm-git-gutter", markers: (view) => view.state.field(blameState).markers }),
          ...(isCpp(initial.path) ? [gutter({ class: "cm-symbol-gutter", markers: (view) => view.state.field(relatedSymbols) })] : []),
          ...(isCpp(initial.path) ? [gutter({ class: "cm-breakpoint-gutter",
            markers: (view) => view.state.field(breakpointState).markers,
            domEventHandlers: { mousedown(view, line, event) {
              if ((event as MouseEvent).button !== 0) return false;
              callbacks.current.onBreakpoint(view.state.doc.lineAt(line.from).number - 1);
              return true;
            } },
          })] : []),
          ...cppSyntax(initial.path),
          EditorView.updateListener.of((update) => {
            if (update.docChanged) callbacks.current.onChange(update.state.sliceDoc());
            if (update.selectionSet || update.docChanged) {
              callbacks.current.onPosition(positionAt(update.view), update.view.scrollDOM.scrollTop);
            }
          }),
          EditorView.domEventHandlers({
            compositionstart() { callbacks.current.onComposition(true); },
            compositionend() { requestAnimationFrame(() => callbacks.current.onComposition(false)); },
            blur() { callbacks.current.onBlur(); },
            mousemove(event, editor) {
              pointer = { x: event.clientX, y: event.clientY };
              commandDown = event.metaKey;
              if (commandDown) drawLink(editor);
            },
            mouseleave(_event, editor) { pointer = null; drawLink(editor); },
            mousedown(event, editor) {
              if (!event.metaKey || event.button !== 0 || !isCpp(initial.path)) return false;
              const index = editor.posAtCoords(event);
              if (index === null) return false;
              event.preventDefault();
              callbacks.current.onDefinition(positionAt(editor, index));
              return true;
            },
            scroll(_event, editor) {
              callbacks.current.onPosition(positionAt(editor), editor.scrollDOM.scrollTop);
            },
          }),
        ],
      }),
    });
    view.current = editor;
    window.addEventListener("keydown", commandKey);
    window.addEventListener("keyup", commandKey);
    const anchor = offset(editor.state, initial.initial);
    editor.dispatch({ selection: { anchor } });
    editor.scrollDOM.scrollTop = initial.scrollTop;
    return () => {
      initial.onPosition(positionAt(editor), editor.scrollDOM.scrollTop);
      window.removeEventListener("keydown", commandKey);
      window.removeEventListener("keyup", commandKey);
      editor.destroy();
      view.current = null;
    };
  }, []);

  useLayoutEffect(() => {
    view.current?.dispatch({ effects: editable.current.reconfigure(EditorState.readOnly.of(props.readOnly)) });
  }, [props.readOnly]);
  useLayoutEffect(() => {
    view.current?.dispatch({ effects: setAttribution.of(props.attribution) });
  }, [props.attribution]);
  useLayoutEffect(() => {
    view.current?.dispatch({ effects: setBreakpoints.of({ lines: props.breakpoints, current: props.debugLine }) });
  }, [props.breakpoints, props.debugLine]);

  return <div className="editor-host" ref={host} />;
});

function basenameForEditor(path: string) {
  return `Editor for ${path.slice(path.lastIndexOf("/") + 1)}`;
}
