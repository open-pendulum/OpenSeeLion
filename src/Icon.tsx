const strokes = {
  build: "M9.7 9.7v9a1.7 1.7 0 0 0 3.4 0v-9M4 5.2h13.7v1.2H20v4h-2.3v1.2h-3.1l-1.5-1.9h-3.4c-1.5 0-2.5 1-3.2 2.2H4l2.4-3.6H4z",
  debug: "M8 9.5a4 4 0 0 1 8 0v5a4 4 0 0 1-8 0z M8 10h8m-4 0v8.5 M9.2 6.5 7 4m7.8 2.5L17 4 M8 10.5l-3.5-2m3.5 5H4m4.4 2.8-3.9 2.2 M16 10.5l3.5-2m-3.5 5H20m-4.4 2.8 3.9 2.2",
  settings: "M9.7 5.2 10.5 2.8h3l.8 2.4 2.4 1.4 2.5-.5 1.5 2.6-1.6 1.9v2.8l1.6 1.9-1.5 2.6-2.5-.5-2.4 1.4-.8 2.4h-3l-.8-2.4-2.4-1.4-2.5.5-1.5-2.6 1.6-1.9v-2.8L3.3 8.7l1.5-2.6 2.5.5z M15 12a3 3 0 1 1-6 0 3 3 0 0 1 6 0z",
  chevron: "M8.5 5.5 15.5 12 8.5 18.5",
  arrowLeft: "M19 12H5m6-6-6 6 6 6",
  arrowRight: "M5 12h14m-6-6 6 6-6 6",
  project: "M3 19V5h6l2 3h10v11z",
  file: "M6 21V3h8l4 4v14z M14 3v5h4 M9 12h6m-6 4h6",
  search: "M16.5 10.5a6 6 0 1 1-12 0 6 6 0 0 1 12 0zM15 15l4.5 4.5",
  changes: "M3 12h5m8 0h5m-5 0a4 4 0 1 1-8 0 4 4 0 0 1 8 0z",
  refresh: "M20 12a8 8 0 1 0-2.34 5.66M20 7v5h-5",
  run: "M8 4.9l11.1 6.4a.8.8 0 0 1 0 1.4L8 19.1a.8.8 0 0 1-1.2-.7V5.6a.8.8 0 0 1 1.2-.7z",
  stop: "M7 4h10a3 3 0 0 1 3 3v10a3 3 0 0 1-3 3H7a3 3 0 0 1-3-3V7a3 3 0 0 1 3-3z",
  cmake: "m12 3 9 17H3zm0 0v17m-4.5-8 13.5 8",
  branch: "M6 9v6m0 0c0-3 8-2 8-6M9 6a3 3 0 1 1-6 0 3 3 0 0 1 6 0zm0 12a3 3 0 1 1-6 0 3 3 0 0 1 6 0zm8-12a3 3 0 1 1-6 0 3 3 0 0 1 6 0z",
  terminal: "M3 5h18v14H3zm4 4 3 3-3 3m6 0h4",
};

export function Icon({ name }: { name: keyof typeof strokes }) {
  return <svg aria-hidden="true" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor"
    strokeWidth="1.65" strokeLinecap="round" strokeLinejoin="round">
    <path d={strokes[name]} transform={name === "build" ? "rotate(36 12 12)" : undefined} />
  </svg>;
}
