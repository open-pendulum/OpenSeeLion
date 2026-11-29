import { useEffect, useRef, useState } from "react";
import type { Appearance } from "./appearance";
import { listen } from "@tauri-apps/api/event";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import { api, messageOf, type TerminalEvent } from "./api";
import "@xterm/xterm/css/xterm.css";

export function TerminalPane({ root, visible, close, appearance, light }: {
  root: string; visible: boolean; close: () => void; appearance: Appearance; light: boolean;
}) {
  const [selected, setSelected] = useState(1);
  const [sessions, setSessions] = useState([1]);
  const sequence = useRef(1);

  function add() {
    const id = ++sequence.current;
    setSessions((old) => [...old, id]);
    setSelected(id);
  }

  function remove(id: number) {
    const remaining = sessions.filter((session) => session !== id);
    setSessions(remaining);
    if (selected === id) setSelected(remaining.at(-1) ?? 0);
  }

  return <section className="dock terminal-dock" aria-label="Terminal" hidden={!visible}>
    <div className="dock-toolbar"><div className="dock-tabs">
      {sessions.map((id) => <div className="terminal-tab" key={id}>
        <button type="button" aria-selected={selected === id} onClick={() => setSelected(id)}>Terminal {id}</button>
        <button type="button" aria-label={`Close Terminal ${id}`} onClick={() => remove(id)}>×</button>
      </div>)}
      <button type="button" aria-label="New terminal" onClick={add}>＋</button>
    </div><button type="button" aria-label="Hide terminal" onClick={close}>−</button></div>
    {sessions.map((id) => <TerminalSession key={id} root={root} id={id} visible={visible && selected === id} appearance={appearance} light={light} />)}
    {!sessions.length && <button type="button" onClick={add}>Open Terminal</button>}
  </section>;
}

function TerminalSession({ root, id, visible, appearance, light }: {
  root: string; id: number; visible: boolean; appearance: Appearance; light: boolean;
}) {
  const host = useRef<HTMLDivElement>(null);
  const liveTerminal = useRef<Terminal | null>(null);
  const fitSession = useRef<() => void>(() => {});

  useEffect(() => {
    const node = host.current;
    if (!node) return;
    const terminal = new Terminal({ cursorBlink: true, scrollback: 6000 });
    liveTerminal.current = terminal;
    const fit = new FitAddon();
    terminal.loadAddon(fit);
    terminal.open(node);
    let disposed = false;
    let started = false;
    let exited = false;
    let writes = Promise.resolve();
    fitSession.current = () => {
      if (!node.clientWidth || !node.clientHeight || disposed) return;
      const cols = terminal.cols;
      const rows = terminal.rows;
      fit.fit();
      if (started && !exited && (cols !== terminal.cols || rows !== terminal.rows)) {
        void api.terminalResize(root, id, terminal.cols, terminal.rows).catch(() => {});
      }
    };
    const input = terminal.onData((data) => {
      if (!started || exited) return;
      writes = writes.then(() => api.terminalWrite(root, id, data)).catch((error: unknown) => terminal.writeln(messageOf(error)));
    });
    const listenData = listen<TerminalEvent>("terminal-data", ({ payload }) => {
      if (payload.root !== root || payload.id !== id || disposed) return;
      if (payload.bytes.length) terminal.write(new Uint8Array(payload.bytes));
      if (payload.exited) {
        exited = true;
        terminal.writeln("\r\nShell exited.");
      }
    });
    void listenData.then(async () => {
      if (disposed) return;
      fitSession.current();
      await api.terminalOpen(root, id, terminal.cols, terminal.rows);
      if (disposed) {
        await api.terminalClose(root, id);
        return;
      }
      started = true;
      fitSession.current();
    }).catch((error: unknown) => { if (!disposed) terminal.writeln(messageOf(error)); });
    const observer = new ResizeObserver(fitSession.current);
    observer.observe(node);
    return () => {
      disposed = true;
      observer.disconnect();
      input.dispose();
      void listenData.then((stop) => stop()).catch(() => {});
      if (started) void api.terminalClose(root, id).catch(() => {});
      terminal.dispose();
      liveTerminal.current = null;
    };
  }, [root, id]);

  useEffect(() => {
    const terminal = liveTerminal.current;
    if (!terminal) return;
    terminal.options.fontFamily = `"${appearance.font}", monospace`;
    terminal.options.fontSize = appearance.size;
    terminal.options.lineHeight = appearance.spacing;
    terminal.options.theme = light ? { background: "#f0f6f6", foreground: "#243843" }
      : { background: "#101922", foreground: "#d5e1e7" };
    if (visible) fitSession.current();
  }, [appearance, light, visible]);
  return <div className="terminal-session" ref={host} hidden={!visible} />;
}
