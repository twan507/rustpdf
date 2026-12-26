import React from "react";
import { UNBROKEN_WORDS } from "../i18n/vi";

/**
 * Two-tone ribbon icons on a 24 px grid: ink outlines the thing, the accent colour shows what
 * happens to it. Page tools share one sheet with a folded corner.
 * Tones: i ink, a accent line, s accent line over a soft fill, b solid accent, p sheet in front,
 * y marker yellow.
 */
type Tone = "i" | "a" | "s" | "b" | "p" | "y";
type Shape = [Tone, string];

const SHEET =
  "M14 3H6.5A1.5 1.5 0 0 0 5 4.5v15A1.5 1.5 0 0 0 6.5 21h11a1.5 1.5 0 0 0 1.5-1.5V8zM14 3v5h5";
/** The sheet with its lower right corner left open for a badge */
const SHEET_BADGE = "M11 21H6.5A1.5 1.5 0 0 1 5 19.5v-15A1.5 1.5 0 0 1 6.5 3H14l5 5v2.5M14 3v5h5";
const LETTER = "M4 6.5V4h12v2.5M10 4v13M7.5 17h4";
const PENCIL = "M13.5 21l.7-3.2 5.6-5.6a1.3 1.3 0 0 1 1.9 0l.6.6a1.3 1.3 0 0 1 0 1.9l-5.6 5.6z";
const POINTER = "M14 11.5l7.5 3.2-3.2 1.3-1.3 3.2z";
const CORNERS =
  "M4 8V5.5A1.5 1.5 0 0 1 5.5 4H8M16 4h2.5A1.5 1.5 0 0 1 20 5.5V8M20 16v2.5a1.5 1.5 0 0 1-1.5 1.5H16M8 20H5.5A1.5 1.5 0 0 1 4 18.5V16";
const LENS = "M10.5 3.5a7 7 0 1 1 0 14 7 7 0 0 1 0-14zM15.6 15.6 21 21";

const ICONS = {
  hand: [
    ["i", "M18 11V6a2 2 0 0 0-4 0M14 10V4a2 2 0 0 0-4 0v2M10 10.5V6a2 2 0 0 0-4 0v8M18 8a2 2 0 1 1 4 0v6a8 8 0 0 1-8 8h-2c-2.8 0-4.5-.9-6-2.3l-3.6-3.6a2 2 0 0 1 2.8-2.9L7 15"],
  ],
  select: [["i", LETTER], ["s", POINTER]],
  open: [
    ["i", "M3 18.5v-13A1.5 1.5 0 0 1 4.5 4H9l2.2 2.5h7.3A1.5 1.5 0 0 1 20 8v2"],
    ["s", "M3 19l2.8-8a1.5 1.5 0 0 1 1.4-1H21.5l-3 8.2a1.2 1.2 0 0 1-1.1.8z"],
  ],
  export: [["i", SHEET_BADGE], ["a", "M12.5 17H21M18 14l3 3-3 3"]],
  zoomOut: [["i", LENS], ["a", "M7.5 10.5h6"]],
  zoomIn: [["i", LENS], ["a", "M7.5 10.5h6M10.5 7.5v6"]],
  fitWidth: [["i", "M4 4v16M20 4v16"], ["a", "M7.5 12h9M10 9.5 7.5 12l2.5 2.5M14 9.5l2.5 2.5-2.5 2.5"]],
  fitPage: [["i", CORNERS], ["s", "M9 7.5h6v9H9z"]],
  zoom100: [
    ["i", "M4.5 5h15A1.5 1.5 0 0 1 21 6.5v11a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 17.5v-11A1.5 1.5 0 0 1 4.5 5z"],
    ["a", "M7 9.7l1.6-1.2v7M15 9.7l1.6-1.2v7M12 10.2v.2M12 13.8v.2"],
  ],
  continuous: [
    ["i", "M4 2.5v5A1.5 1.5 0 0 0 5.5 9h8A1.5 1.5 0 0 0 15 7.5v-5M4 21.5v-5A1.5 1.5 0 0 1 5.5 15h8a1.5 1.5 0 0 1 1.5 1.5v5"],
    ["a", "M19.5 5v14M17.5 7l2-2 2 2M17.5 17l2 2 2-2"],
  ],
  singlePage: [["i", SHEET], ["a", "M8.5 12.5h7M8.5 16h7"]],
  reflow: [["i", SHEET], ["a", "M9 12.3V11h6v1.3M12 11v6.5M10.9 17.5h2.2"]],
  present: [
    ["i", "M3 4h18M4.5 4v10.5A1.5 1.5 0 0 0 6 16h12a1.5 1.5 0 0 0 1.5-1.5V4M12 16v2M8.5 21l3.5-3 3.5 3"],
    ["s", "M10.4 7.4l4.2 2.6-4.2 2.6z"],
  ],
  editText: [["i", LETTER], ["s", PENCIL]],
  addText: [["i", LETTER], ["a", "M18 13.5v7M14.5 17h7"]],
  editParagraph: [["i", "M4 5h16M4 9.5h16M4 14h7M4 18.5h5.5"], ["s", PENCIL]],
  splitText: [["i", "M4 4h16M4 8h16M4 16h16M4 20h10"], ["a", "M3 12h3M8.5 12h3M14 12h3M19.5 12h1.5"]],
  highlight: [["i", "M8.4 13.4 15.9 4a1.3 1.3 0 0 1 1.9-.2l2.3 1.9a1.3 1.3 0 0 1 .2 1.9l-7.5 9.3-4.6 1zM11.2 10l4.4 3.5"], ["y", "M4 21h16"]],
  underline: [["i", "M6 6.5V4h12v2.5M12 4v12M9.8 16h4.4"], ["y", "M5 20.5h14"]],
  scanClean: [["i", SHEET_BADGE], ["s", "M17 12l1.3 3.7L22 17l-3.7 1.3L17 22l-1.3-3.7L12 17l3.7-1.3z"]],
  photoScan: [
    ["i", "M4.5 7H7l1.8-2.5h6.4L17 7h2.5A1.5 1.5 0 0 1 21 8.5v9a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 17.5v-9A1.5 1.5 0 0 1 4.5 7z"],
    ["s", "M12 9.2a3.7 3.7 0 1 1 0 7.4 3.7 3.7 0 0 1 0-7.4z"],
  ],
  ocr: [["i", CORNERS], ["a", "M8 10V8.3h8V10M12 8.3v7.4M10.4 15.7h3.2"]],
  image: [
    ["i", "M12.5 19.5h-8A1.5 1.5 0 0 1 3 18V6a1.5 1.5 0 0 1 1.5-1.5h15A1.5 1.5 0 0 1 21 6v5.5M3.2 16.5l5-5.3 4.8 4.8"],
    ["a", "M15.5 7.8a1.4 1.4 0 1 1 0 2.8 1.4 1.4 0 0 1 0-2.8zM18.5 14.5v7M15 18h7"],
  ],
  rect: [["s", "M4 6h16v12H4z"]],
  roundRect: [["s", "M8.5 6h7A4.5 4.5 0 0 1 20 10.5v3a4.5 4.5 0 0 1-4.5 4.5h-7A4.5 4.5 0 0 1 4 13.5v-3A4.5 4.5 0 0 1 8.5 6z"]],
  ellipse: [["s", "M12 4.5a7.5 7.5 0 1 1 0 15 7.5 7.5 0 0 1 0-15z"]],
  line: [["a", "M5 19 19 5"]],
  arrow: [["i", "M5 19 18.5 5.5"], ["a", "M11 5h8v8"]],
  editObject: [["i", "M12 15.5H5.5A1.5 1.5 0 0 1 4 14V5.5A1.5 1.5 0 0 1 5.5 4H14a1.5 1.5 0 0 1 1.5 1.5V9"], ["s", POINTER]],
  bringFront: [["i", "M4 4h10v10H4z"], ["p", "M10 10h10v10H10z"], ["s", "M10 10h10v10H10z"]],
  sendBack: [["s", "M4 4h10v10H4z"], ["p", "M10 10h10v10H10z"], ["i", "M10 10h10v10H10z"]],
  trash: [
    ["i", "M4 7h16M6 7l.9 12.6A1.5 1.5 0 0 0 8.4 21h7.2a1.5 1.5 0 0 0 1.5-1.4L18 7M9 7V4.5a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1V7"],
    ["a", "M10 11v6M14 11v6"],
  ],
  rulers: [["i", "M3 8h18v8H3z"], ["a", "M7 8v3M11 8v4.5M15 8v3M19 8v0"]],
  grid: [["i", "M4 4h16v16H4z"], ["a", "M4 9.3h16M4 14.7h16M9.3 4v16M14.7 4v16"]],
  snap: [["i", "M5 4h4v8a3 3 0 0 0 6 0V4h4v8a7 7 0 0 1-14 0z"], ["a", "M5 8h4M15 8h4"]],
  eraser: [["i", "M13.2 4.8a1.5 1.5 0 0 1 2.1 0l4 4a1.5 1.5 0 0 1 0 2.1L11.5 19H8l-3.6-3.6a1.5 1.5 0 0 1 0-2.1zM8.8 9.2l6.1 6.1"], ["a", "M13 20.5h8"]],
  note: [
    ["i", "M4.5 4h15A1.5 1.5 0 0 1 21 5.5v10a1.5 1.5 0 0 1-1.5 1.5H13l-4.5 4v-4h-4A1.5 1.5 0 0 1 3 15.5v-10A1.5 1.5 0 0 1 4.5 4z"],
    ["a", "M7.5 8.7h9M7.5 12.3h6"],
  ],
  stamp: [
    ["i", "M9.7 13c.5-1.8.1-3-.7-4.2a3.6 3.6 0 1 1 6 0c-.8 1.2-1.2 2.4-.7 4.2M5 17.5v-2A2.5 2.5 0 0 1 7.5 13h9a2.5 2.5 0 0 1 2.5 2.5v2z"],
    ["a", "M5 21h14"],
  ],
  flatten: [["i", "M12 3l9 4.7-9 4.7-9-4.7z"], ["a", "M3 12.2l9 4.7 9-4.7M3 16.5l9 4.7 9-4.7"]],
  distance: [["i", "M3 13h18v6.5H3zM7.5 13v2.5M12 13v3.5M16.5 13v2.5"], ["a", "M3.5 7h17M6 4.5 3.5 7 6 9.5M18 4.5 20.5 7 18 9.5"]],
  area: [["s", "M5.5 8 13 4.5l6.5 5.5-3 9-10.5-2z"], ["i", "M4 6.5h3v3H4zM11.5 3h3v3h-3zM18 8.5h3v3h-3zM15 17.5h3v3h-3zM4.5 15.5h3v3h-3z"]],
  calibrate: [["i", "M12 3.5a1.8 1.8 0 1 1 0 3.6 1.8 1.8 0 0 1 0-3.6zM11.2 7 5.5 20.5M12.8 7l5.7 13.5"], ["a", "M4.5 14c4.7 3.2 10.3 3.2 15 0"]],
  organize: [["i", "M4 3.5h6.5v7.5H4zM13.5 3.5H20v7.5h-6.5zM4 13.5h6.5V21H4z"], ["s", "M13.5 13.5H20V21h-6.5z"]],
  addPage: [["i", SHEET_BADGE], ["a", "M17.5 13.5v7M14 17h7"]],
  deletePage: [["i", SHEET_BADGE], ["a", "M14.5 14.5l5.5 5.5M20 14.5 14.5 20"]],
  blankPages: [["i", SHEET_BADGE], ["a", "M16.5 12.8a3.6 3.6 0 1 1 0 7.2 3.6 3.6 0 0 1 0-7.2zM19.1 19l2.6 2.6"]],
  rotateLeft: [["i", "M5 10.5h8.5V21H5z"], ["a", "M19.5 14.5A9 9 0 0 0 10 5M12.8 2.3 10 5l2.8 2.7"]],
  rotateRight: [["i", "M10.5 10.5H19V21h-8.5z"], ["a", "M4.5 14.5A9 9 0 0 1 14 5M11.2 2.3 14 5l-2.8 2.7"]],
  autoRotate: [
    ["i", "M8.5 7.5h7v9h-7z"],
    ["a", "M3.5 12.5A8.5 8.5 0 0 1 17.5 5.5M17.7 2.3v3.4h-3.4M20.5 11.5a8.5 8.5 0 0 1-14 7M6.3 21.7v-3.4h3.4"],
  ],
  crop: [["i", "M7 2.5V17h14.5"], ["a", "M2.5 7H17v14.5"]],
  resizePage: [["i", SHEET_BADGE], ["a", "M13.5 13.5 21 21M21 17v4h-4M13.5 17v-3.5H17"]],
  splitPage: [
    ["i", "M9.5 4h-4A1.5 1.5 0 0 0 4 5.5v13A1.5 1.5 0 0 0 5.5 20h4M14.5 4h4A1.5 1.5 0 0 1 20 5.5v13a1.5 1.5 0 0 1-1.5 1.5h-4"],
    ["a", "M12 2.5v3M12 8v3M12 13.5v3M12 19v2.5"],
  ],
  pageNumbers: [["i", SHEET], ["a", "M10.8 11.5l-1 6M14.4 11.5l-1 6M8.7 13.4h7M8.3 15.7h7"]],
  watermark: [["i", SHEET], ["s", "M12 10.5c2 2.4 3 3.8 3 5.1a3 3 0 0 1-6 0c0-1.3 1-2.7 3-5.1z"]],
  merge: [["i", "M2.5 3.5H9V11H2.5zM2.5 13H9v7.5H2.5z"], ["a", "M11 12h4M13 9.8l2.2 2.2-2.2 2.2"], ["s", "M17 7h5v10h-5z"]],
  combinePages: [
    ["i", "M8 5.5v-1A1.5 1.5 0 0 1 9.5 3h9A1.5 1.5 0 0 1 20 4.5v11a1.5 1.5 0 0 1-1.5 1.5h-1"],
    ["s", "M5.5 7h8A1.5 1.5 0 0 1 15 8.5v11a1.5 1.5 0 0 1-1.5 1.5h-8A1.5 1.5 0 0 1 4 19.5v-11A1.5 1.5 0 0 1 5.5 7z"],
    ["a", "M9.5 11.2v5.6M6.7 14h5.6"],
  ],
  splitFile: [
    ["i", "M5 9V4.5A1.5 1.5 0 0 1 6.5 3H14l5 5v1M14 3v5h5M5 15v4.5A1.5 1.5 0 0 0 6.5 21h11a1.5 1.5 0 0 0 1.5-1.5V15"],
    ["a", "M2.5 12H6M9 12h2.5M14 12h2.5M19 12h2.5"],
  ],
  nup: [["i", "M4.5 3h15v18h-15z"], ["s", "M7.3 6h3.6v4.7H7.3zM13.1 6h3.6v4.7h-3.6zM7.3 13.3h3.6V18H7.3zM13.1 13.3h3.6V18h-3.6z"]],
  booklet: [["i", "M12 6.5C10 5 7 4.5 3 4.5v13c4 0 7 .5 9 2 2-1.5 5-2 9-2v-13c-4 0-7 .5-9 2z"], ["a", "M12 6.5v13M15 9c1-.4 2-.6 3.3-.7M15 12.2c1-.4 2-.6 3.3-.7"]],
  compress: [["i", "M4 3.5h16M4 20.5h16"], ["a", "M12 6v4.7M9.7 8.5l2.3 2.3 2.3-2.3M12 18v-4.7M9.7 15.5l2.3-2.3 2.3 2.3"]],
  digitalSign: [["i", SHEET_BADGE], ["s", "M17 11.8a3.2 3.2 0 1 1 0 6.4 3.2 3.2 0 0 1 0-6.4z"], ["a", "M15.2 17.8l-.7 4 2.5-1.3 2.5 1.3-.7-4"]],
  quickSign: [["i", "M14.2 3.8a1.5 1.5 0 0 1 2.1 0l2.9 2.9a1.5 1.5 0 0 1 0 2.1L9 19l-5 1 1-5zM12 6l5 5"], ["a", "M12 20.5c1.6-2.6 2.8-2.6 3.6 0 1.4-2 2.8-2 5.4-.3"]],
  verify: [["i", "M12 3l7.5 3v5.5c0 4.6-3 7.8-7.5 9.5-4.5-1.7-7.5-4.9-7.5-9.5V6z"], ["a", "M8.5 12l2.5 2.5 4.6-5"]],
  redact: [["i", SHEET], ["b", "M8 11h8v3H8z"], ["i", "M8 17.5h4.5"]],
  password: [
    ["i", "M6.5 10.5h11A1.5 1.5 0 0 1 19 12v7.5a1.5 1.5 0 0 1-1.5 1.5h-11A1.5 1.5 0 0 1 5 19.5V12a1.5 1.5 0 0 1 1.5-1.5zM8 10.5V7a4 4 0 0 1 8 0v3.5"],
    ["a", "M12 13.8a1.3 1.3 0 1 1 0 2.6 1.3 1.3 0 0 1 0-2.6zM12 16.4v1.8"],
  ],
  source: [["i", SHEET], ["a", "M10 11.8 7.8 14.3l2.2 2.5M14 11.8l2.2 2.5-2.2 2.5"]],
  sideBySide: [["i", "M4.5 4h15A1.5 1.5 0 0 1 21 5.5v13a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 18.5v-13A1.5 1.5 0 0 1 4.5 4z"], ["a", "M12 4v16M15 8.5h3M15 12h3"]],
  savePdf: [["i", SHEET_BADGE], ["a", "M17.5 13v8M14.5 18l3 3 3-3"]],
  reload: [["i", "M4 12a8 8 0 0 1 13.7-5.6L20 8.5"], ["a", "M20 4v4.5h-4.5"], ["i", "M20 12a8 8 0 0 1-13.7 5.6L4 15.5"], ["a", "M4 20v-4.5h4.5"]],
} satisfies Record<string, Shape[]>;

export type RibbonIconName = keyof typeof ICONS;

export const RibbonIcon: React.FC<{ name: RibbonIconName }> = ({ name }) => (
  <svg className="ribbon-icon" viewBox="0 0 24 24" aria-hidden="true">
    {(ICONS[name] as Shape[]).map(([tone, d], i) => (
      <path key={i} className={`tone-${tone}`} d={d} />
    ))}
  </svg>
);

/** Button text, set on two lines where it is long enough to widen the button. */
export const ToolLabel: React.FC<{ text: string }> = ({ text }) => {
  const words = text.split(" ");
  if (text.length < 9 || words.length < 2) return <span>{text}</span>;
  const width = (cut: number) =>
    Math.max(words.slice(0, cut).join(" ").length, words.slice(cut).join(" ").length);
  const cuts = words.map((_, i) => i).slice(1);
  const whole = cuts.filter((i) => !UNBROKEN_WORDS.has(`${words[i - 1]} ${words[i]}`.toLowerCase()));
  const cut = (whole.length ? whole : cuts).reduce((best, i) => (width(i) < width(best) ? i : best));
  return (
    <span>
      {words.slice(0, cut).join(" ") + " "}
      <br />
      {words.slice(cut).join(" ")}
    </span>
  );
};
