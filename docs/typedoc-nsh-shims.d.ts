// Minimal NSH and runtime ambient declarations used by TypeDoc when generating
// API docs without requiring a prior Rust build of `canopy-plugin/types/`.

declare function setTimeout(callback: (...args: unknown[]) => void, ms?: number): number;
declare function clearTimeout(id: number): void;

declare const crypto: {
  randomUUID(): string;
};

declare module "nsh" {
  /** Reactive read accessor provided by NSH signals and memos. */
  export interface Accessor<T> {
    (): T;
  }

  /** Reactive writable signal provided by NSH. */
  export interface Signal<T> extends Accessor<T> {
    set(value: T): void;
    update(fn: (value: T) => T): void;
  }

  export interface SignalOptions<T> {
    equals?: false | ((previous: T, next: T) => boolean);
  }

  export namespace JSX {
    export type Element = unknown;
    export interface IntrinsicElements {
      [elemName: string]: Record<string, unknown>;
    }
  }

  export interface Context<T> extends Accessor<T> {
    Provider: (props: { value: T; children?: JSX.Element }) => JSX.Element;
  }

  export function signal<T>(value: T, options?: SignalOptions<T>): Signal<T>;
  export function signal<T = undefined>(): Signal<T | undefined>;
  export function computed<T>(fn: () => T, options?: SignalOptions<T>): Accessor<T>;
  export function effect(fn: () => void | (() => void)): void;
  export function cleanup(fn: () => void): void;
  export function context<T>(defaultValue: T): Context<T>;
  export function setTheme(theme: unknown): void;
  export function setColorScheme(scheme: "light" | "dark" | "system"): void;
  export function nativeComponent<P = Record<string, unknown>, R = Record<string, unknown>>(
    name: string,
    options?: Record<string, unknown>,
  ): (props: P & { class?: string; style?: Record<string, unknown>; ref?: (r: R) => void }) => JSX.Element;
  export function View(props: Record<string, unknown>): JSX.Element;
  export function Text(props: Record<string, unknown>): JSX.Element;

  export const host: {
    params?: Record<string, unknown>;
    call(channel: string, payload?: unknown): Promise<unknown>;
    post(channel: string, payload?: unknown): void;
    on(event: string, handler: (payload: unknown) => void): () => void;
  };
}

declare module "nsh/base" {
  /** Line/column position inside an NSH `<Editor>`. */
  export interface EditorPosition {
    line: number;
    column: number;
  }

  /** Half-open range inside an NSH `<Editor>`. */
  export interface EditorRange {
    start: EditorPosition;
    end: EditorPosition;
  }

  /** Range decoration rendered inside an NSH `<Editor>`. */
  export interface EditorDecoration {
    range: EditorRange;
    class?: string | null;
    style?: Record<string, unknown> | null;
    label?: string | null;
    labelClass?: string | null;
    labelStyle?: Record<string, unknown> | null;
  }

  /** Inline, widget, or node decoration rendered inside an NSH `<RichEditor>`. */
  export interface RichDecoration {
    from: number;
    to?: number | null;
    kind: "inline" | "widget" | "node";
    attrs?: Record<string, unknown> | null;
    widget?: string | null;
    side?: number | null;
    inclusiveStart?: boolean | null;
    inclusiveEnd?: boolean | null;
    spec?: Record<string, unknown> | null;
  }

  /** Imperative session handle for an NSH `<RichEditor>`. */
  export declare class RichEditorSession {
    private constructor();
    readonly selection: { from: number; to: number; anchor?: number; head?: number; type?: string };
    readonly revision: number;
    readonly composing: boolean;
    readonly isFocused: boolean;
    readonly isEditable: boolean;
    setEditable(editable: boolean): void;
    getMarkdown(): string;
    setContent(content: string | unknown, format?: string | null): void;
    run(command: unknown): boolean;
    coordsAtPos(pos: number): unknown | null;
    setDecorations(pluginKey: string, decorations: RichDecoration[]): void;
    on(event: string, listener: (value: unknown) => void): () => void;
  }

  export function setTextSelection(from: number, to?: number): unknown;
}
