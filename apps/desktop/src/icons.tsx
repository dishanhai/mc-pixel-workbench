import type { ReactNode } from "react";

const paths = {
  folder: <path d="M3 6h7l2 2h9v11H3z"/>,
  file: <><path d="M6 3h8l4 4v14H6zM14 3v5h4"/><path d="M9 15h6m-6-3h6"/></>,
  save: <><path d="M4 4h13l3 3v13H4z"/><path d="M8 4v6h8V4M8 20v-6h8v6"/></>,
  select: <rect x="4" y="4" width="16" height="16" rx="2" strokeDasharray="3 2"/>,
  pen: <><path d="M4 16 16 4l4 4L8 20l-4 1zM13 7l4 4"/><path d="M4 16l4 4"/></>,
  erase: <path d="m4 14 9-10 7 7-8 9H9zM9 9l7 7M12 20h8"/>,
  sample: <><path d="m7 13 8-8 4 4-8 8-5 1z"/><path d="m12 7 5 5M6 18l-2 2"/></>,
  hand: <path d="M8 12V6a1.5 1.5 0 0 1 3 0v5-7a1.5 1.5 0 0 1 3 0v7-5a1.5 1.5 0 0 1 3 0v6-2a1.5 1.5 0 0 1 3 0v4c0 4-3 7-6 7h-2c-3 0-4-2-5-4l-3-3c-2-2 0-4 2-2l2 2"/>,
  undo: <path d="m8 5-4 4 4 4M4 9h10a4 4 0 0 1 0 8h-3"/>,
  redo: <path d="m16 5 4 4-4 4m4-4H10a4 4 0 0 0 0 8h3"/>,
  grid: <path d="M4 4h16v16H4zM4 12h16M12 4v16"/>,
  fit: <path d="M4 9V4h5m6 0h5v5m0 6v5h-5m-6 0H4v-5m5-6h6v6H9z"/>,
  plus: <path d="M5 12h14m-7-7v14"/>,
  minus: <path d="M5 12h14"/>,
  search: <><circle cx="10.5" cy="10.5" r="5.5"/><path d="m15 15 5 5"/></>,
  image: <><path d="M4 5h16v14H4zM4 17l5-5 3 3 3-3 5 5"/><circle cx="15.5" cy="9" r=".9"/></>,
  diff: <path d="M3 5h18v14H3zM12 5v14M6 12h3m6 0h3m-1.5-1.5v3"/>,
  play: <path d="M8 5l11 7-11 7z"/>,
  pause: <path d="M9 5v14m6-14v14"/>,
  reload: <><path d="M19 8A8 8 0 1 0 20 14"/><path d="M19 3v5h-5"/></>,
  close: <path d="m6 6 12 12M18 6 6 18"/>,
  lock: <><path d="M6 10h12v10H6zM9 10V7a3 3 0 0 1 6 0v3"/><path d="M12 14v2"/></>,
  check: <path d="m5 12 4 4 10-10"/>,
  next: <path d="m9 6 6 6-6 6"/>,
  previous: <path d="m15 6-6 6 6 6"/>,
} satisfies Record<string, ReactNode>;

export function Icon({ name, size = 17 }: { name: keyof typeof paths; size?: number }) {
  return <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor"
    strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">{paths[name]}</svg>;
}

export function Mark({ size = 30 }: { size?: number }) {
  return <svg width={size} height={size} viewBox="0 0 16 16" aria-hidden="true">
    <path fill="currentColor" d="M1 1h9v1H2v8H1zM5 14h9V6h1v9H5z"/>
    <path fill="var(--amber)" d="M4 4h4v4H4zM9 8h3v4H9zM4 9h3v3H4z"/>
  </svg>;
}
