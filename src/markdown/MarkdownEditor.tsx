import {
  forwardRef,
  useEffect,
  useImperativeHandle,
  useRef,
} from "react";
import { Compartment, EditorState } from "@codemirror/state";
import { EditorView, keymap } from "@codemirror/view";
import { defaultKeymap, history, historyKeymap, redo, undo } from "@codemirror/commands";
import { markdown } from "@codemirror/lang-markdown";
import { languages } from "@codemirror/language-data";
import { oneDark } from "@codemirror/theme-one-dark";
import { basicSetup } from "codemirror";

export type MdFormatKind =
  | "h1"
  | "h2"
  | "h3"
  | "bold"
  | "italic"
  | "code"
  | "codeblock"
  | "quote"
  | "task"
  | "table"
  | "callout"
  | "link"
  | "image";

export interface EditorScrollPayload {
  fracLine: number;
  scrollTop: number;
  maxScroll: number;
  totalLines: number;
}

export interface MarkdownEditorHandle {
  insertFormat: (kind: MdFormatKind) => void;
  scrollToLine: (line1Based: number) => void;
  setScrollToFractionalLine: (fracLine: number, edge?: "top" | "bottom") => void;
  getScrollPayload: () => EditorScrollPayload | null;
  undo: () => void;
  redo: () => void;
  focus: () => void;
}

interface MarkdownEditorProps {
  value: string;
  theme: "light" | "dark";
  fontSizePx?: number;
  onChange: (next: string) => void;
  onEditorScroll?: (payload: EditorScrollPayload) => void;
  onUserScrollIntent?: () => void;
}

export const MarkdownEditor = forwardRef<MarkdownEditorHandle, MarkdownEditorProps>(
  ({ value, theme, fontSizePx = 14, onChange, onEditorScroll, onUserScrollIntent }, ref) => {
    const hostRef = useRef<HTMLDivElement | null>(null);
    const viewRef = useRef<EditorView | null>(null);
    const themeCompartment = useRef(new Compartment());
    const fontCompartment = useRef(new Compartment());
    const onChangeRef = useRef(onChange);
    onChangeRef.current = onChange;
    const onEditorScrollRef = useRef(onEditorScroll);
    onEditorScrollRef.current = onEditorScroll;
    const onUserScrollIntentRef = useRef(onUserScrollIntent);
    onUserScrollIntentRef.current = onUserScrollIntent;
    const suppressExternalSyncRef = useRef(false);
    const isProgrammaticScrollRef = useRef(false);

    useEffect(() => {
      const host = hostRef.current;
      if (!host) return;

      const buildThemeExt = (th: "light" | "dark") =>
        th === "dark"
          ? oneDark
          : EditorView.theme({
              "&": { backgroundColor: "var(--surface)", color: "var(--text)" },
              ".cm-gutters": {
                backgroundColor: "var(--surface-alt)",
                color: "var(--text-muted)",
                borderRight: "1px solid var(--border)",
              },
              ".cm-activeLineGutter": { backgroundColor: "var(--accent-soft)" },
              ".cm-activeLine": { backgroundColor: "rgba(0,0,0,0.03)" },
            });

      const buildFontExt = (sz: number) =>
        EditorView.theme({
          ".cm-content": {
            fontFamily: '"Cascadia Code", "Consolas", monospace',
            fontSize: `${sz}px`,
            lineHeight: "1.6",
            padding: "16px 12px",
          },
          ".cm-scroller": { overflow: "auto" },
        });

      const state = EditorState.create({
        doc: value,
        extensions: [
          basicSetup,
          history(),
          keymap.of([...defaultKeymap, ...historyKeymap]),
          markdown({ codeLanguages: languages }),
          EditorView.lineWrapping,
          themeCompartment.current.of(buildThemeExt(theme)),
          fontCompartment.current.of(buildFontExt(fontSizePx)),
          EditorView.updateListener.of((update) => {
            if (update.docChanged) {
              suppressExternalSyncRef.current = true;
              onChangeRef.current(update.state.doc.toString());
              queueMicrotask(() => {
                suppressExternalSyncRef.current = false;
              });
            }
          }),
        ],
      });

      const view = new EditorView({ state, parent: host });
      viewRef.current = view;

      const scroller = view.scrollDOM;
      let scrollRafId: number | null = null;

      const emitScroll = () => {
        scrollRafId = null;
        if (isProgrammaticScrollRef.current || !onEditorScrollRef.current) return;
        const scrollTop = scroller.scrollTop;
        const maxScroll = Math.max(0, scroller.scrollHeight - scroller.clientHeight);
        const block = view.lineBlockAtHeight(scrollTop);
        const lineObj = view.state.doc.lineAt(block.from);
        const frac =
          block.height > 0
            ? Math.max(0, Math.min(1, (scrollTop - block.top) / block.height))
            : 0;
        onEditorScrollRef.current({
          fracLine: lineObj.number + frac,
          scrollTop,
          maxScroll,
          totalLines: view.state.doc.lines,
        });
      };

      const onScrollerScroll = () => {
        if (isProgrammaticScrollRef.current) return;
        if (scrollRafId !== null) return;
        scrollRafId = requestAnimationFrame(emitScroll);
      };

      const onIntent = () => {
        onUserScrollIntentRef.current?.();
      };

      scroller.addEventListener("scroll", onScrollerScroll, { passive: true });
      scroller.addEventListener("wheel", onIntent, { passive: true });
      scroller.addEventListener("mousedown", onIntent, { passive: true });
      scroller.addEventListener("touchstart", onIntent, { passive: true });

      return () => {
        if (scrollRafId !== null) {
          cancelAnimationFrame(scrollRafId);
        }
        scroller.removeEventListener("scroll", onScrollerScroll);
        scroller.removeEventListener("wheel", onIntent);
        scroller.removeEventListener("mousedown", onIntent);
        scroller.removeEventListener("touchstart", onIntent);
        view.destroy();
        viewRef.current = null;
      };
      // eslint-disable-next-line react-hooks/exhaustive-deps
    }, []);

    useEffect(() => {
      const view = viewRef.current;
      if (!view) return;
      const ext =
        theme === "dark"
          ? oneDark
          : EditorView.theme({
              "&": { backgroundColor: "var(--surface)", color: "var(--text)" },
              ".cm-gutters": {
                backgroundColor: "var(--surface-alt)",
                color: "var(--text-muted)",
                borderRight: "1px solid var(--border)",
              },
              ".cm-activeLineGutter": { backgroundColor: "var(--accent-soft)" },
              ".cm-activeLine": { backgroundColor: "rgba(0,0,0,0.03)" },
            });
      view.dispatch({ effects: themeCompartment.current.reconfigure(ext) });
    }, [theme]);

    useEffect(() => {
      const view = viewRef.current;
      if (!view) return;
      view.dispatch({
        effects: fontCompartment.current.reconfigure(
          EditorView.theme({
            ".cm-content": {
              fontFamily: '"Cascadia Code", "Consolas", monospace',
              fontSize: `${fontSizePx}px`,
              lineHeight: "1.6",
              padding: "16px 12px",
            },
            ".cm-scroller": { overflow: "auto" },
          })
        ),
      });
    }, [fontSizePx]);

    useEffect(() => {
      const view = viewRef.current;
      if (!view || suppressExternalSyncRef.current) return;
      const cur = view.state.doc.toString();
      if (cur !== value) {
        view.dispatch({
          changes: { from: 0, to: cur.length, insert: value },
        });
      }
    }, [value]);

    useImperativeHandle(ref, () => ({
      insertFormat: (kind) => {
        const view = viewRef.current;
        if (!view) return;
        const { from, to } = view.state.selection.main;
        const sel = view.state.sliceDoc(from, to);

        const wrapInline = (before: string, after: string, placeholder: string) => {
          const inner = sel || placeholder;
          const text = `${before}${inner}${after}`;
          view.dispatch({
            changes: { from, to, insert: text },
            selection: {
              anchor: from + before.length,
              head: from + before.length + inner.length,
            },
          });
        };

        const prefixLine = (prefix: string) => {
          const line = view.state.doc.lineAt(from);
          view.dispatch({
            changes: { from: line.from, to: line.from, insert: prefix },
          });
        };

        switch (kind) {
          case "h1":
            prefixLine("# ");
            break;
          case "h2":
            prefixLine("## ");
            break;
          case "h3":
            prefixLine("### ");
            break;
          case "bold":
            wrapInline("**", "**", "bold text");
            break;
          case "italic":
            wrapInline("*", "*", "italic text");
            break;
          case "code":
            wrapInline("`", "`", "code");
            break;
          case "codeblock":
            wrapInline("\n```ts\n", "\n```\n", "// code");
            break;
          case "quote":
            prefixLine("> ");
            break;
          case "task":
            prefixLine("- [ ] ");
            break;
          case "table":
            wrapInline(
              "\n| Column 1 | Column 2 |\n| --- | --- |\n| ",
              " | Value |\n",
              "Value"
            );
            break;
          case "callout":
            wrapInline("\n> [!NOTE]\n> ", "\n", "Key note here");
            break;
          case "link":
            wrapInline("[", "](https://)", "link text");
            break;
          case "image":
            wrapInline("![", "](./images/image.png)", "alt text");
            break;
        }
        view.focus();
      },
      scrollToLine: (line1Based) => {
        const view = viewRef.current;
        if (!view) return;
        const clamped = Math.max(1, Math.min(view.state.doc.lines, line1Based));
        const line = view.state.doc.line(clamped);
        view.dispatch({
          selection: { anchor: line.from },
          effects: EditorView.scrollIntoView(line.from, { y: "start", yMargin: 24 }),
        });
      },
      setScrollToFractionalLine: (fracLine, edge) => {
        const view = viewRef.current;
        if (!view) return;
        const scroller = view.scrollDOM;
        const maxScroll = Math.max(0, scroller.scrollHeight - scroller.clientHeight);
        let targetTop = 0;

        if (edge === "top") {
          targetTop = 0;
        } else if (edge === "bottom") {
          targetTop = maxScroll;
        } else {
          const totalLines = view.state.doc.lines;
          const clampedLine = Math.max(1, Math.min(totalLines, Math.floor(fracLine)));
          const frac = Math.max(0, Math.min(1, fracLine - clampedLine));
          const lineInfo = view.state.doc.line(clampedLine);
          const block = view.lineBlockAt(lineInfo.from);
          targetTop = Math.max(0, Math.min(maxScroll, block.top + frac * block.height));
        }

        if (Math.abs(scroller.scrollTop - targetTop) < 0.5) return;
        isProgrammaticScrollRef.current = true;
        scroller.scrollTop = targetTop;
        requestAnimationFrame(() => {
          isProgrammaticScrollRef.current = false;
        });
      },
      getScrollPayload: () => {
        const view = viewRef.current;
        if (!view) return null;
        const scroller = view.scrollDOM;
        const scrollTop = scroller.scrollTop;
        const maxScroll = Math.max(0, scroller.scrollHeight - scroller.clientHeight);
        const block = view.lineBlockAtHeight(scrollTop);
        const lineObj = view.state.doc.lineAt(block.from);
        const frac =
          block.height > 0
            ? Math.max(0, Math.min(1, (scrollTop - block.top) / block.height))
            : 0;
        return {
          fracLine: lineObj.number + frac,
          scrollTop,
          maxScroll,
          totalLines: view.state.doc.lines,
        };
      },
      undo: () => {
        if (viewRef.current) undo(viewRef.current);
      },
      redo: () => {
        if (viewRef.current) redo(viewRef.current);
      },
      focus: () => {
        viewRef.current?.focus();
      },
    }));

    return <div ref={hostRef} className="md-editor-host" />;
  }
);

MarkdownEditor.displayName = "MarkdownEditor";
