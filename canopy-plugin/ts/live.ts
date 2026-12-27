/**
 * Canopy LiveObjects schema DSL, typed CRDT transaction builders, and
 * optimistic JS mirror engine.
 *
 * Keeps zero UI/NSH dependencies so plugin schemas can be shared verbatim
 * between QuickJS server services (`@canopy-oss/plugin-sdk/server`) and NSH
 * frontends (`@canopy-oss/plugin-sdk/client`).
 */

import type {
  ContainerAddress,
  ContainerKind,
  CreateLiveObjectRequest,
  GetOrCreateLiveObjectRequest,
  LiveContainerDiff,
  LiveDiffBatch,
  LiveDiffKind,
  LiveDiffOrigin,
  LiveListDiffItem,
  LiveObjectCursorWire,
  LiveObjectPageWire,
  LiveObjectQueryRequest,
  LiveObjectRecordWire,
  LiveObjectRefWire,
  LiveObjectSnapshotWire,
  LiveOp,
  LiveSyncStateWire,
  LiveTextDelta,
  LiveTreeDiffItem,
  MutateLiveObjectResponse,
  PathSegment,
} from "./generated";

export type {
  ContainerAddress,
  ContainerKind,
  CreateLiveObjectRequest,
  GetOrCreateLiveObjectRequest,
  LiveContainerDiff,
  LiveDiffBatch,
  LiveDiffKind,
  LiveDiffOrigin,
  LiveListDiffItem,
  LiveObjectCursorWire as LiveObjectCursor,
  LiveObjectPageWire as LiveObjectPage,
  LiveObjectQueryRequest as LiveObjectQuery,
  LiveObjectRecordWire as LiveObjectRecord,
  LiveObjectRefWire as LiveObjectRef,
  LiveObjectSnapshotWire as LiveObjectSnapshot,
  LiveOp,
  LiveSyncStateWire as LiveSyncState,
  LiveTextDelta,
  LiveTreeDiffItem,
  MutateLiveObjectResponse,
  PathSegment,
};

/** Materialized JSON snapshot of one node inside a CRDT tree container. */
export interface LiveTreeNodeSnapshot<
  Meta extends Record<string, unknown> = Record<string, unknown>,
> {
  id: string;
  parent: string | null;
  index: number;
  fractional_index: string;
  meta: Meta;
  children: LiveTreeNodeSnapshot<Meta>[];
}

/** Schema descriptor for a CRDT LWW map root container. */
export interface LiveMapSchema<T extends Record<string, unknown> = Record<string, unknown>> {
  readonly kind: "map";
  readonly _type?: T;
}

/** Schema descriptor for a CRDT ordered list root container. */
export interface LiveListSchema<T = unknown> {
  readonly kind: "list";
  readonly _type?: T;
}

/** Schema descriptor for a CRDT reorderable movable-list root container. */
export interface LiveMovableListSchema<T = unknown> {
  readonly kind: "movable_list";
  readonly _type?: T;
}

/** Schema descriptor for a CRDT movable hierarchy tree root container. */
export interface LiveTreeSchema<Meta extends Record<string, unknown> = Record<string, unknown>> {
  readonly kind: "tree";
  readonly _type?: Meta;
}

/** Schema descriptor for a CRDT collaborative text root container. */
export interface LiveTextSchema {
  readonly kind: "text";
}

/** Schema descriptor for a CRDT commutative counter root container. */
export interface LiveCounterSchema {
  readonly kind: "counter";
}

/** Union of supported root container schema descriptors. */
export type LiveRootFieldSchema =
  | LiveMapSchema<any>
  | LiveListSchema<any>
  | LiveMovableListSchema<any>
  | LiveTreeSchema<any>
  | LiveTextSchema
  | LiveCounterSchema;

/** Map of root container names to their CRDT schema descriptors. */
export type LiveSchemaDef = Record<string, LiveRootFieldSchema>;

/** Declarative CRDT document schema shared between server RPCs and client views. */
export interface LiveSchema<S extends LiveSchemaDef = LiveSchemaDef> {
  readonly kind: string;
  readonly roots: S;
}

/** Inferred materialized JS snapshot type for a `LiveSchema`. */
export type InferLiveSnapshot<S extends LiveSchemaDef> = {
  [K in keyof S]: S[K] extends LiveMapSchema<infer T>
    ? T
    : S[K] extends LiveListSchema<infer T>
      ? T[]
      : S[K] extends LiveMovableListSchema<infer T>
        ? T[]
        : S[K] extends LiveTreeSchema<infer Meta>
          ? LiveTreeNodeSnapshot<Meta>[]
          : S[K] extends LiveTextSchema
            ? string
            : S[K] extends LiveCounterSchema
              ? number
              : unknown;
};

/** Declares a LWW key-value map container root. */
export function liveMap<
  T extends Record<string, unknown> = Record<string, unknown>,
>(): LiveMapSchema<T> {
  return { kind: "map" };
}

/** Declares an ordered list container root. */
export function liveList<T = unknown>(): LiveListSchema<T> {
  return { kind: "list" };
}

/** Declares a reorderable movable list container root. */
export function liveMovableList<T = unknown>(): LiveMovableListSchema<T> {
  return { kind: "movable_list" };
}

/** Declares a movable hierarchy tree container root. */
export function liveTree<
  Meta extends Record<string, unknown> = Record<string, unknown>,
>(): LiveTreeSchema<Meta> {
  return { kind: "tree" };
}

/** Declares a collaborative rich/plain text container root. */
export function liveText(): LiveTextSchema {
  return { kind: "text" };
}

/** Declares a commutative numeric counter container root. */
export function liveCounter(): LiveCounterSchema {
  return { kind: "counter" };
}

/** Defines a typed LiveObject schema with its `kind` identifier and root containers. */
export function liveSchema<S extends LiveSchemaDef>(kind: string, roots: S): LiveSchema<S> {
  return { kind, roots };
}

/** Typed mutation handle for a CRDT map container. */
export interface LiveMapTx<T extends Record<string, unknown> = Record<string, unknown>> {
  /** Sets a typed key-value entry on the map. */
  set<K extends keyof T & string>(key: K, value: T[K]): this;
  /** Sets an untyped key-value entry on the map. */
  set(key: string, value: unknown): this;
  /** Deletes a key from the map. */
  delete(key: string): this;
  /** Creates a nested CRDT child container at `key`. */
  setContainer(key: string, kind: ContainerKind): this;
  /** Returns a nested map transaction handle for `key`. */
  map<N extends Record<string, unknown> = Record<string, unknown>>(key: string): LiveMapTx<N>;
  /** Returns a nested list transaction handle for `key`. */
  list<N = unknown>(key: string): LiveListTx<N>;
  /** Returns a nested movable-list transaction handle for `key`. */
  movableList<N = unknown>(key: string): LiveMovableListTx<N>;
  /** Returns a nested tree transaction handle for `key`. */
  tree<M extends Record<string, unknown> = Record<string, unknown>>(key: string): LiveTreeTx<M>;
  /** Returns a nested text transaction handle for `key`. */
  text(key: string): LiveTextTx;
  /** Returns a nested counter transaction handle for `key`. */
  counter(key: string): LiveCounterTx;
}

/** Typed mutation handle for a CRDT list container. */
export interface LiveListTx<T = unknown> {
  /** Inserts `value` at zero-based `index`. */
  insert(index: number, value: T): this;
  /** Appends `value` to the end of the list. */
  push(value: T): this;
  /** Deletes `len` items (default `1`) starting at `index`. */
  delete(index: number, len?: number): this;
  /** Inserts a nested CRDT child container at `index`. */
  insertContainer(index: number, kind: ContainerKind): this;
}

/** Typed mutation handle for a CRDT movable list container. */
export interface LiveMovableListTx<T = unknown> {
  /** Inserts `value` at zero-based `index`. */
  insert(index: number, value: T): this;
  /** Appends `value` to the end of the list. */
  push(value: T): this;
  /** Replaces the item at `index` in place. */
  set(index: number, value: T): this;
  /** Moves the item at `from` to `to`. */
  move(from: number, to: number): this;
  /** Deletes `len` items (default `1`) starting at `index`. */
  delete(index: number, len?: number): this;
  /** Inserts a nested CRDT child container at `index`. */
  insertContainer(index: number, kind: ContainerKind): this;
}

/** Options for creating a node inside a CRDT tree container. */
export interface LiveTreeCreateOptions<
  Meta extends Record<string, unknown> = Record<string, unknown>,
> {
  /** Parent node ID, or `null` to insert at the tree root. */
  parent?: string | null;
  /** Optional zero-based sibling insertion index. */
  index?: number;
  /** Initial key-value metadata written to the node's attached map. */
  meta?: Partial<Meta>;
  /** Optional temporary client reference ID reconciled after commit. */
  clientRef?: string;
}

/** Typed mutation handle for a CRDT movable tree container. */
export interface LiveTreeTx<Meta extends Record<string, unknown> = Record<string, unknown>> {
  /** Creates a new tree node and returns its temporary client reference ID. */
  create(options?: LiveTreeCreateOptions<Meta>): string;
  /** Moves an existing node to a new parent and/or sibling index. */
  move(nodeId: string, options: { parent?: string | null; index?: number }): this;
  /** Deletes a node and its subtree. */
  delete(nodeId: string): this;
  /** Returns the CRDT map handle for a node's metadata. */
  meta(nodeId: string): LiveMapTx<Meta>;
}

/** Typed mutation handle for a CRDT text container. */
export interface LiveTextTx {
  /** Inserts `text` at character offset `index`. */
  insert(index: number, text: string): this;
  /** Deletes `len` characters starting at `index`. */
  delete(index: number, len: number): this;
  /** Replaces the full text content using minimal CRDT diffing. */
  update(text: string): this;
  /** Applies an inline formatting mark across `[start, end)`. */
  mark(start: number, end: number, key: string, value: unknown): this;
  /** Removes an inline formatting mark across `[start, end)`. */
  unmark(start: number, end: number, key: string): this;
}

/** Typed mutation handle for a CRDT counter container. */
export interface LiveCounterTx {
  /** Increments (or decrements with a negative value) the counter by `delta`. */
  inc(delta: number): this;
}

/** Typed transaction root map inferred from a `LiveSchemaDef`. */
export type LiveTx<S extends LiveSchemaDef> = {
  readonly [K in keyof S]: S[K] extends LiveMapSchema<infer T>
    ? LiveMapTx<T>
    : S[K] extends LiveListSchema<infer T>
      ? LiveListTx<T>
      : S[K] extends LiveMovableListSchema<infer T>
        ? LiveMovableListTx<T>
        : S[K] extends LiveTreeSchema<infer Meta>
          ? LiveTreeTx<Meta>
          : S[K] extends LiveTextSchema
            ? LiveTextTx
            : S[K] extends LiveCounterSchema
              ? LiveCounterTx
              : never;
} & {
  raw(op: LiveOp): void;
};

interface TxBuildContext {
  readonly ops: LiveOp[];
  nextTempId(): string;
  lengthAt(address: ContainerAddress): number;
  bumpLengthAt(address: ContainerAddress, delta: number): void;
}

function extendAddress(
  base: ContainerAddress,
  segment: PathSegment,
): ContainerAddress {
  return {
    root: base.root,
    rootKind: base.rootKind,
    path: [...(base.path ?? []), segment],
  };
}

function addressKey(address: ContainerAddress): string {
  const parts = [address.root, address.rootKind];

  for (const seg of address.path ?? []) {
    if (seg.type === "map") {
      parts.push(`m:${seg.key}`);
    } else if (seg.type === "list") {
      parts.push(`l:${seg.index}`);
    } else {
      parts.push(`t:${seg.nodeId}`);
    }
  }

  return parts.join("/");
}

function createMapTx<T extends Record<string, unknown>>(
  target: ContainerAddress,
  ctx: TxBuildContext,
): LiveMapTx<T> {
  const tx: LiveMapTx<T> = {
    set(key: string, value: unknown) {
      ctx.ops.push({ op: "map_set", target, key, value });
      return tx;
    },
    delete(key: string) {
      ctx.ops.push({ op: "map_delete", target, key });
      return tx;
    },
    setContainer(key: string, kind: ContainerKind) {
      ctx.ops.push({ op: "map_set_container", target, key, kind });
      return tx;
    },
    map<N extends Record<string, unknown>>(key: string) {
      return createMapTx<N>(extendAddress(target, { type: "map", key }), ctx);
    },
    list<N>(key: string) {
      return createListTx<N>(extendAddress(target, { type: "map", key }), ctx);
    },
    movableList<N>(key: string) {
      return createMovableListTx<N>(extendAddress(target, { type: "map", key }), ctx);
    },
    tree<M extends Record<string, unknown>>(key: string) {
      return createTreeTx<M>(extendAddress(target, { type: "map", key }), ctx);
    },
    text(key: string) {
      return createTextTx(extendAddress(target, { type: "map", key }), ctx);
    },
    counter(key: string) {
      return createCounterTx(extendAddress(target, { type: "map", key }), ctx);
    },
  };

  return tx;
}

function createListTx<T>(target: ContainerAddress, ctx: TxBuildContext): LiveListTx<T> {
  const tx: LiveListTx<T> = {
    insert(index: number, value: T) {
      ctx.ops.push({ op: "list_insert", target, index, value });
      ctx.bumpLengthAt(target, 1);
      return tx;
    },
    push(value: T) {
      const index = ctx.lengthAt(target);
      ctx.ops.push({ op: "list_insert", target, index, value });
      ctx.bumpLengthAt(target, 1);
      return tx;
    },
    delete(index: number, len = 1) {
      ctx.ops.push({ op: "list_delete", target, index, len });
      ctx.bumpLengthAt(target, -len);
      return tx;
    },
    insertContainer(index: number, kind: ContainerKind) {
      ctx.ops.push({ op: "list_insert_container", target, index, kind });
      ctx.bumpLengthAt(target, 1);
      return tx;
    },
  };

  return tx;
}

function createMovableListTx<T>(
  target: ContainerAddress,
  ctx: TxBuildContext,
): LiveMovableListTx<T> {
  const tx: LiveMovableListTx<T> = {
    insert(index: number, value: T) {
      ctx.ops.push({ op: "movable_list_insert", target, index, value });
      ctx.bumpLengthAt(target, 1);
      return tx;
    },
    push(value: T) {
      const index = ctx.lengthAt(target);
      ctx.ops.push({ op: "movable_list_insert", target, index, value });
      ctx.bumpLengthAt(target, 1);
      return tx;
    },
    set(index: number, value: T) {
      ctx.ops.push({ op: "movable_list_set", target, index, value });
      return tx;
    },
    move(from: number, to: number) {
      ctx.ops.push({ op: "movable_list_move", target, from, to });
      return tx;
    },
    delete(index: number, len = 1) {
      ctx.ops.push({ op: "movable_list_delete", target, index, len });
      ctx.bumpLengthAt(target, -len);
      return tx;
    },
    insertContainer(index: number, kind: ContainerKind) {
      ctx.ops.push({ op: "movable_list_insert_container", target, index, kind });
      ctx.bumpLengthAt(target, 1);
      return tx;
    },
  };

  return tx;
}

function createTreeTx<Meta extends Record<string, unknown>>(
  target: ContainerAddress,
  ctx: TxBuildContext,
): LiveTreeTx<Meta> {
  const tx: LiveTreeTx<Meta> = {
    create(options) {
      const clientRef = options?.clientRef ?? ctx.nextTempId();

      ctx.ops.push({
        op: "tree_create",
        target,
        clientRef,
        ...(options?.parent ? { parent: options.parent } : {}),
        ...(options?.index !== undefined ? { index: options.index } : {}),
        ...(options?.meta !== undefined ? { meta: options.meta as Record<string, unknown> } : {}),
      });

      return clientRef;
    },
    move(nodeId: string, options) {
      ctx.ops.push({
        op: "tree_move",
        target,
        nodeId,
        ...(options.parent ? { parent: options.parent } : {}),
        ...(options.index !== undefined ? { index: options.index } : {}),
      });

      return tx;
    },
    delete(nodeId: string) {
      ctx.ops.push({ op: "tree_delete", target, nodeId });
      return tx;
    },
    meta(nodeId: string) {
      return createMapTx<Meta>(extendAddress(target, { type: "tree_meta", nodeId }), ctx);
    },
  };

  return tx;
}

function createTextTx(target: ContainerAddress, ctx: TxBuildContext): LiveTextTx {
  const tx: LiveTextTx = {
    insert(index: number, text: string) {
      ctx.ops.push({ op: "text_insert", target, index, text });
      return tx;
    },
    delete(index: number, len: number) {
      ctx.ops.push({ op: "text_delete", target, index, len });
      return tx;
    },
    update(text: string) {
      ctx.ops.push({ op: "text_update", target, text });
      return tx;
    },
    mark(start: number, end: number, key: string, value: unknown) {
      ctx.ops.push({ op: "text_mark", target, start, end, key, value });
      return tx;
    },
    unmark(start: number, end: number, key: string) {
      ctx.ops.push({ op: "text_unmark", target, start, end, key });
      return tx;
    },
  };

  return tx;
}

function createCounterTx(target: ContainerAddress, ctx: TxBuildContext): LiveCounterTx {
  const tx: LiveCounterTx = {
    inc(delta: number) {
      ctx.ops.push({ op: "counter_inc", target, delta });
      return tx;
    },
  };

  return tx;
}

let globalTempCounter = 0;

/** Builds an ordered `LiveOp[]` batch using typed schema handles. */
export function buildLiveOps<S extends LiveSchemaDef>(
  schema: LiveSchema<S>,
  fn: (tx: LiveTx<S>) => void,
  currentSnapshot?: Partial<InferLiveSnapshot<S>>,
): LiveOp[] {
  const ops: LiveOp[] = [];
  const lengthCache = new Map<string, number>();

  const ctx: TxBuildContext = {
    ops,
    nextTempId() {
      globalTempCounter += 1;
      return `__tmp_${globalTempCounter}`;
    },
    lengthAt(address: ContainerAddress): number {
      const key = addressKey(address);
      const cached = lengthCache.get(key);

      if (cached !== undefined) {
        return cached;
      }

      const resolved = currentSnapshot ? readAtAddress(currentSnapshot as Record<string, unknown>, address) : undefined;
      const len = Array.isArray(resolved) ? resolved.length : 0;
      lengthCache.set(key, len);

      return len;
    },
    bumpLengthAt(address: ContainerAddress, delta: number) {
      const key = addressKey(address);
      const next = Math.max(0, ctx.lengthAt(address) + delta);
      lengthCache.set(key, next);
    },
  };

  const txObj: Record<string, unknown> = {
    raw(op: LiveOp) {
      ops.push(op);
    },
  };

  for (const [name, field] of Object.entries(schema.roots)) {
    const target: ContainerAddress = { root: name, rootKind: field.kind };

    switch (field.kind) {
      case "map":
        txObj[name] = createMapTx(target, ctx);
        break;
      case "list":
        txObj[name] = createListTx(target, ctx);
        break;
      case "movable_list":
        txObj[name] = createMovableListTx(target, ctx);
        break;
      case "tree":
        txObj[name] = createTreeTx(target, ctx);
        break;
      case "text":
        txObj[name] = createTextTx(target, ctx);
        break;
      case "counter":
        txObj[name] = createCounterTx(target, ctx);
        break;
    }
  }

  fn(txObj as LiveTx<S>);

  return ops;
}

function defaultForContainerKind(kind: ContainerKind): unknown {
  switch (kind) {
    case "map":
      return {};
    case "list":
    case "movable_list":
    case "tree":
      return [];
    case "text":
      return "";
    case "counter":
      return 0;
  }
}

function cloneJson<T>(value: T): T {
  if (value === null || typeof value !== "object") {
    return value;
  }

  if (Array.isArray(value)) {
    return value.map(cloneJson) as unknown as T;
  }

  const out: Record<string, unknown> = {};

  for (const [k, v] of Object.entries(value as Record<string, unknown>)) {
    out[k] = cloneJson(v);
  }

  return out as T;
}

function findTreeNode(
  nodes: LiveTreeNodeSnapshot[],
  nodeId: string,
): { node: LiveTreeNodeSnapshot; siblings: LiveTreeNodeSnapshot[]; index: number } | null {
  for (let i = 0; i < nodes.length; i++) {
    const node = nodes[i];

    if (node.id === nodeId) {
      return { node, siblings: nodes, index: i };
    }

    if (Array.isArray(node.children) && node.children.length > 0) {
      const nested = findTreeNode(node.children, nodeId);

      if (nested) {
        return nested;
      }
    }
  }

  return null;
}

function reindexTreeSiblings(siblings: LiveTreeNodeSnapshot[], parentId: string | null): void {
  for (let i = 0; i < siblings.length; i++) {
    siblings[i].index = i;
    siblings[i].parent = parentId;
  }
}

function normalizeTreeNodes(raw: unknown): LiveTreeNodeSnapshot[] {
  if (!Array.isArray(raw)) {
    return [];
  }

  return raw.map((item, idx) => {
    const obj = (item && typeof item === "object" ? item : {}) as Record<string, unknown>;
    const fractional =
      typeof obj.fractional_index === "string"
        ? obj.fractional_index
        : typeof obj.fractionalIndex === "string"
          ? obj.fractionalIndex
          : "";

    return {
      id: typeof obj.id === "string" ? obj.id : "",
      parent: typeof obj.parent === "string" ? obj.parent : null,
      index: typeof obj.index === "number" ? obj.index : idx,
      fractional_index: fractional,
      meta:
        obj.meta && typeof obj.meta === "object" && !Array.isArray(obj.meta)
          ? cloneJson(obj.meta as Record<string, unknown>)
          : {},
      children: normalizeTreeNodes(obj.children),
    };
  });
}

function replaceTreeNodeIdsDeep(
  value: unknown,
  aliases: Record<string, string>,
): boolean {
  if (Array.isArray(value)) {
    let changed = false;

    for (const item of value) {
      if (item && typeof item === "object" && !Array.isArray(item)) {
        const rec = item as Record<string, unknown>;

        if (typeof rec.id === "string" && aliases[rec.id]) {
          rec.id = aliases[rec.id];
          changed = true;
        }

        if (typeof rec.parent === "string" && aliases[rec.parent]) {
          rec.parent = aliases[rec.parent];
          changed = true;
        }

        if (Array.isArray(rec.children) && replaceTreeNodeIdsDeep(rec.children, aliases)) {
          changed = true;
        }

        if (rec.meta && typeof rec.meta === "object" && replaceTreeNodeIdsDeep(rec.meta, aliases)) {
          changed = true;
        }
      } else if (replaceTreeNodeIdsDeep(item, aliases)) {
        changed = true;
      }
    }

    return changed;
  }

  if (value && typeof value === "object") {
    let changed = false;

    for (const child of Object.values(value as Record<string, unknown>)) {
      if (replaceTreeNodeIdsDeep(child, aliases)) {
        changed = true;
      }
    }

    return changed;
  }

  return false;
}

function readAtAddress(
  roots: Record<string, unknown>,
  address: ContainerAddress,
): unknown {
  let current: unknown = roots[address.root];

  for (const seg of address.path ?? []) {
    if (current === null || current === undefined) {
      return undefined;
    }

    if (seg.type === "map") {
      if (typeof current !== "object" || Array.isArray(current)) {
        return undefined;
      }

      current = (current as Record<string, unknown>)[seg.key];
    } else if (seg.type === "list") {
      if (!Array.isArray(current)) {
        return undefined;
      }

      current = current[seg.index];
    } else {
      if (!Array.isArray(current)) {
        return undefined;
      }

      const found = findTreeNode(current as LiveTreeNodeSnapshot[], seg.nodeId);

      if (!found) {
        return undefined;
      }

      current = found.node.meta;
    }
  }

  return current;
}

function mutateAtAddress(
  roots: Record<string, unknown>,
  address: ContainerAddress,
  updater: (current: unknown) => unknown,
): void {
  const path = address.path ?? [];

  if (path.length === 0) {
    const existing =
      roots[address.root] !== undefined
        ? roots[address.root]
        : defaultForContainerKind(address.rootKind);

    roots[address.root] = updater(existing);
    return;
  }

  if (roots[address.root] === undefined) {
    roots[address.root] = defaultForContainerKind(address.rootKind);
  }

  // Shallow-clone along the root container so root-level equality detects changes.
  roots[address.root] = cloneJson(roots[address.root]);

  let current: unknown = roots[address.root];

  for (let i = 0; i < path.length - 1; i++) {
    const seg = path[i];

    if (seg.type === "map") {
      if (!current || typeof current !== "object" || Array.isArray(current)) {
        return;
      }

      const map = current as Record<string, unknown>;

      if (map[seg.key] === undefined) {
        map[seg.key] = {};
      }

      current = map[seg.key];
    } else if (seg.type === "list") {
      if (!Array.isArray(current) || seg.index < 0 || seg.index >= current.length) {
        return;
      }

      current = current[seg.index];
    } else {
      if (!Array.isArray(current)) {
        return;
      }

      const found = findTreeNode(current as LiveTreeNodeSnapshot[], seg.nodeId);

      if (!found) {
        return;
      }

      current = found.node.meta;
    }
  }

  const last = path[path.length - 1];

  if (last.type === "map") {
    if (!current || typeof current !== "object" || Array.isArray(current)) {
      return;
    }

    const map = current as Record<string, unknown>;
    map[last.key] = updater(map[last.key]);
  } else if (last.type === "list") {
    if (!Array.isArray(current) || last.index < 0 || last.index >= current.length) {
      return;
    }

    current[last.index] = updater(current[last.index]);
  } else {
    if (!Array.isArray(current)) {
      return;
    }

    const found = findTreeNode(current as LiveTreeNodeSnapshot[], last.nodeId);

    if (!found) {
      return;
    }

    const updated = updater(found.node.meta);
    found.node.meta =
      updated && typeof updated === "object" && !Array.isArray(updated)
        ? (updated as Record<string, unknown>)
        : {};
  }
}

function applyTextDelta(current: string, delta: readonly LiveTextDelta[]): string {
  const chars = Array.from(current);
  const out: string[] = [];
  let cursor = 0;

  for (const item of delta) {
    if (item.op === "retain") {
      const end = Math.min(cursor + item.retain, chars.length);

      for (let i = cursor; i < end; i++) {
        out.push(chars[i]);
      }

      cursor = end;
    } else if (item.op === "insert") {
      out.push(item.insert);
    } else if (item.op === "delete") {
      cursor = Math.min(cursor + item.delete, chars.length);
    }
  }

  for (let i = cursor; i < chars.length; i++) {
    out.push(chars[i]);
  }

  return out.join("");
}

function applyListDelta(current: unknown[], delta: readonly LiveListDiffItem[]): unknown[] {
  const out: unknown[] = [];
  let cursor = 0;

  for (const item of delta) {
    if (item.op === "retain") {
      const end = Math.min(cursor + item.retain, current.length);

      for (let i = cursor; i < end; i++) {
        out.push(current[i]);
      }

      cursor = end;
    } else if (item.op === "delete") {
      cursor = Math.min(cursor + item.delete, current.length);
    } else if (item.op === "insert") {
      for (const value of item.insert) {
        out.push(cloneJson(value));
      }
    }
  }

  for (let i = cursor; i < current.length; i++) {
    out.push(current[i]);
  }

  return out;
}

function applyTreeDiffItems(
  roots: LiveTreeNodeSnapshot[],
  items: readonly LiveTreeDiffItem[],
): LiveTreeNodeSnapshot[] {
  const next = cloneJson(roots);

  for (const item of items) {
    if (item.op === "create") {
      const existing = findTreeNode(next, item.nodeId);

      if (existing) {
        existing.node.meta =
          item.meta && typeof item.meta === "object" && !Array.isArray(item.meta)
            ? cloneJson(item.meta as Record<string, unknown>)
            : existing.node.meta;
        continue;
      }

      const parentId = item.parent ?? null;
      const targetSiblings = parentId
        ? findTreeNode(next, parentId)?.node.children ?? next
        : next;

      const node: LiveTreeNodeSnapshot = {
        id: item.nodeId,
        parent: parentId,
        index: item.index,
        fractional_index: item.fractionalIndex,
        meta:
          item.meta && typeof item.meta === "object" && !Array.isArray(item.meta)
            ? cloneJson(item.meta as Record<string, unknown>)
            : {},
        children: [],
      };

      const insertIdx = Math.max(0, Math.min(item.index, targetSiblings.length));
      targetSiblings.splice(insertIdx, 0, node);
      reindexTreeSiblings(targetSiblings, parentId);
    } else if (item.op === "move") {
      const existing = findTreeNode(next, item.nodeId);

      if (!existing) {
        continue;
      }

      const [moved] = existing.siblings.splice(existing.index, 1);
      reindexTreeSiblings(existing.siblings, moved.parent);

      const parentId = item.parent ?? null;
      const targetSiblings = parentId
        ? findTreeNode(next, parentId)?.node.children ?? next
        : next;

      moved.parent = parentId;
      moved.fractional_index = item.fractionalIndex;

      const insertIdx = Math.max(0, Math.min(item.index, targetSiblings.length));
      targetSiblings.splice(insertIdx, 0, moved);
      reindexTreeSiblings(targetSiblings, parentId);
    } else if (item.op === "delete") {
      const existing = findTreeNode(next, item.nodeId);

      if (!existing) {
        continue;
      }

      const [removed] = existing.siblings.splice(existing.index, 1);
      reindexTreeSiblings(existing.siblings, removed.parent);
    }
  }

  return next;
}

/**
 * Optimistic in-memory JS mirror of a LiveObject document.
 *
 * Applies local structured operations synchronously for zero-latency UI updates
 * and reconciles remote, undo, redo, and sibling-handle diffs emitted by the
 * host-owned Rust CRDT replica.
 */
export class LiveMirror<S extends LiveSchemaDef> {
  public readonly schema: LiveSchema<S>;
  private state: Record<string, unknown>;
  private readonly tempAliases = new Map<string, string>();

  constructor(schema: LiveSchema<S>, initialSnapshot?: unknown) {
    this.schema = schema;
    this.state = this.normalizeSnapshot(initialSnapshot);
  }

  /** Replaces the entire mirror state from a materialized host snapshot. */
  reset(snapshot: unknown): void {
    this.tempAliases.clear();
    this.state = this.normalizeSnapshot(snapshot);
  }

  /** Returns the current immutable-root materialized snapshot. */
  snapshot(): InferLiveSnapshot<S> {
    return this.state as InferLiveSnapshot<S>;
  }

  /** Resolves an optimistic client temp ref to its canonical CRDT tree node ID if known. */
  resolveTreeId(id: string): string {
    return this.tempAliases.get(id) ?? id;
  }

  /** Applies local operations synchronously to the mirror and returns touched root names. */
  applyOps(ops: readonly LiveOp[]): Set<string> {
    const touched = new Set<string>();

    if (ops.length === 0) {
      return touched;
    }

    const nextState: Record<string, unknown> = { ...this.state };

    for (const op of ops) {
      touched.add(op.target.root);
      this.applySingleOp(nextState, op);
    }

    this.state = nextState;

    return touched;
  }

  /** Applies a host-emitted diff batch and reconciles any optimistic temp tree refs. */
  applyDiffBatch(
    batch: LiveDiffBatch,
    createdTreeNodes?: Record<string, string>,
  ): Set<string> {
    const touched = new Set<string>();
    const nextState: Record<string, unknown> = { ...this.state };

    if (createdTreeNodes && Object.keys(createdTreeNodes).length > 0) {
      for (const [tempId, canonicalId] of Object.entries(createdTreeNodes)) {
        this.tempAliases.set(tempId, canonicalId);
      }

      for (const [rootName, rootValue] of Object.entries(nextState)) {
        if (rootValue && typeof rootValue === "object") {
          const cloned = cloneJson(rootValue);

          if (replaceTreeNodeIdsDeep(cloned, createdTreeNodes)) {
            nextState[rootName] = cloned;
            touched.add(rootName);
          }
        }
      }
    }

    for (const entry of batch.diffs) {
      touched.add(entry.target.root);
      this.applyContainerDiff(nextState, entry);
    }

    if (touched.size > 0) {
      this.state = nextState;
    }

    return touched;
  }

  private normalizeSnapshot(raw: unknown): Record<string, unknown> {
    const incoming =
      raw && typeof raw === "object" && !Array.isArray(raw)
        ? (raw as Record<string, unknown>)
        : {};
    const out: Record<string, unknown> = {};

    for (const [name, field] of Object.entries(this.schema.roots)) {
      const value = incoming[name];

      if (value === undefined) {
        out[name] = defaultForContainerKind(field.kind);
      } else if (field.kind === "tree") {
        out[name] = normalizeTreeNodes(value);
      } else {
        out[name] = cloneJson(value);
      }
    }

    for (const [name, value] of Object.entries(incoming)) {
      if (!(name in out)) {
        out[name] = cloneJson(value);
      }
    }

    return out;
  }

  private resolveAddress(address: ContainerAddress): ContainerAddress {
    if (!address.path || address.path.length === 0) {
      return address;
    }

    return {
      root: address.root,
      rootKind: address.rootKind,
      path: address.path.map((seg) =>
        seg.type === "tree_meta" ? { type: "tree_meta", nodeId: this.resolveTreeId(seg.nodeId) } : seg,
      ),
    };
  }

  private applySingleOp(roots: Record<string, unknown>, op: LiveOp): void {
    const target = this.resolveAddress(op.target);

    switch (op.op) {
      case "map_set":
        mutateAtAddress(roots, target, (cur) => {
          const map =
            cur && typeof cur === "object" && !Array.isArray(cur)
              ? { ...(cur as Record<string, unknown>) }
              : {};
          map[op.key] = cloneJson(op.value);
          return map;
        });
        break;

      case "map_set_container":
        mutateAtAddress(roots, target, (cur) => {
          const map =
            cur && typeof cur === "object" && !Array.isArray(cur)
              ? { ...(cur as Record<string, unknown>) }
              : {};

          map[op.key] = defaultForContainerKind(op.kind);

          return map;
        });
        break;

      case "map_delete":
        mutateAtAddress(roots, target, (cur) => {
          const map =
            cur && typeof cur === "object" && !Array.isArray(cur)
              ? { ...(cur as Record<string, unknown>) }
              : {};
          delete map[op.key];
          return map;
        });
        break;

      case "list_insert":
      case "movable_list_insert":
        mutateAtAddress(roots, target, (cur) => {
          const list = Array.isArray(cur) ? [...cur] : [];
          const idx = Math.max(0, Math.min(op.index, list.length));
          list.splice(idx, 0, cloneJson(op.value));
          return list;
        });
        break;

      case "list_insert_container":
      case "movable_list_insert_container":
        mutateAtAddress(roots, target, (cur) => {
          const list = Array.isArray(cur) ? [...cur] : [];
          const idx = Math.max(0, Math.min(op.index, list.length));
          list.splice(idx, 0, defaultForContainerKind(op.kind));
          return list;
        });
        break;

      case "list_delete":
      case "movable_list_delete":
        mutateAtAddress(roots, target, (cur) => {
          const list = Array.isArray(cur) ? [...cur] : [];
          list.splice(Math.max(0, op.index), Math.max(0, op.len));
          return list;
        });
        break;

      case "movable_list_set":
        mutateAtAddress(roots, target, (cur) => {
          const list = Array.isArray(cur) ? [...cur] : [];

          if (op.index >= 0 && op.index < list.length) {
            list[op.index] = cloneJson(op.value);
          }

          return list;
        });
        break;

      case "movable_list_move":
        mutateAtAddress(roots, target, (cur) => {
          const list = Array.isArray(cur) ? [...cur] : [];

          if (op.from >= 0 && op.from < list.length) {
            const [item] = list.splice(op.from, 1);
            const dest = Math.max(0, Math.min(op.to, list.length));
            list.splice(dest, 0, item);
          }

          return list;
        });
        break;

      case "tree_create":
        mutateAtAddress(roots, target, (cur) => {
          const tree = cloneJson(Array.isArray(cur) ? (cur as LiveTreeNodeSnapshot[]) : []);
          const parentId = op.parent ? this.resolveTreeId(op.parent) : null;
          const siblings = parentId
            ? findTreeNode(tree, parentId)?.node.children ?? tree
            : tree;
          const nodeId = op.clientRef ?? `__tmp_local_${Date.now()}`;
          const insertIdx =
            op.index !== undefined
              ? Math.max(0, Math.min(op.index, siblings.length))
              : siblings.length;

          siblings.splice(insertIdx, 0, {
            id: nodeId,
            parent: parentId,
            index: insertIdx,
            fractional_index: "",
            meta: op.meta ? cloneJson(op.meta) : {},
            children: [],
          });

          reindexTreeSiblings(siblings, parentId);
          return tree;
        });
        break;

      case "tree_move":
        mutateAtAddress(roots, target, (cur) => {
          const tree = cloneJson(Array.isArray(cur) ? (cur as LiveTreeNodeSnapshot[]) : []);
          const nodeId = this.resolveTreeId(op.nodeId);
          const found = findTreeNode(tree, nodeId);

          if (!found) {
            return tree;
          }

          const [moved] = found.siblings.splice(found.index, 1);
          reindexTreeSiblings(found.siblings, moved.parent);

          const parentId = op.parent ? this.resolveTreeId(op.parent) : null;
          const siblings = parentId
            ? findTreeNode(tree, parentId)?.node.children ?? tree
            : tree;
          const insertIdx =
            op.index !== undefined
              ? Math.max(0, Math.min(op.index, siblings.length))
              : siblings.length;

          moved.parent = parentId;
          siblings.splice(insertIdx, 0, moved);
          reindexTreeSiblings(siblings, parentId);
          return tree;
        });
        break;

      case "tree_delete":
        mutateAtAddress(roots, target, (cur) => {
          const tree = cloneJson(Array.isArray(cur) ? (cur as LiveTreeNodeSnapshot[]) : []);
          const nodeId = this.resolveTreeId(op.nodeId);
          const found = findTreeNode(tree, nodeId);

          if (found) {
            const [removed] = found.siblings.splice(found.index, 1);
            reindexTreeSiblings(found.siblings, removed.parent);
          }

          return tree;
        });
        break;

      case "text_insert":
        mutateAtAddress(roots, target, (cur) => {
          const chars = Array.from(typeof cur === "string" ? cur : "");
          const idx = Math.max(0, Math.min(op.index, chars.length));
          chars.splice(idx, 0, op.text);
          return chars.join("");
        });
        break;

      case "text_delete":
        mutateAtAddress(roots, target, (cur) => {
          const chars = Array.from(typeof cur === "string" ? cur : "");
          const idx = Math.max(0, Math.min(op.index, chars.length));
          chars.splice(idx, Math.max(0, op.len));
          return chars.join("");
        });
        break;

      case "text_update":
        mutateAtAddress(roots, target, () => op.text);
        break;

      case "text_mark":
      case "text_unmark":
        // Formatting marks live inside LoroText and do not alter plain string text mirror.
        break;

      case "counter_inc":
        mutateAtAddress(roots, target, (cur) => (typeof cur === "number" ? cur : 0) + op.delta);
        break;
    }
  }

  private applyContainerDiff(
    roots: Record<string, unknown>,
    entry: LiveContainerDiff,
  ): void {
    const target = this.resolveAddress(entry.target);
    const diff: LiveDiffKind = entry.diff;

    switch (diff.type) {
      case "map":
        mutateAtAddress(roots, target, (cur) => {
          const map =
            cur && typeof cur === "object" && !Array.isArray(cur)
              ? { ...(cur as Record<string, unknown>) }
              : {};

          for (const [key, value] of Object.entries(diff.updated)) {
            map[key] = cloneJson(value);
          }

          for (const key of diff.deleted ?? []) {
            delete map[key];
          }

          return map;
        });
        break;

      case "list":
        mutateAtAddress(roots, target, (cur) =>
          applyListDelta(Array.isArray(cur) ? cur : [], diff.delta),
        );
        break;

      case "text":
        mutateAtAddress(roots, target, (cur) =>
          applyTextDelta(typeof cur === "string" ? cur : "", diff.delta),
        );
        break;

      case "tree":
        mutateAtAddress(roots, target, (cur) =>
          applyTreeDiffItems(Array.isArray(cur) ? (cur as LiveTreeNodeSnapshot[]) : [], diff.items),
        );
        break;

      case "counter":
        mutateAtAddress(roots, target, (cur) => (typeof cur === "number" ? cur : 0) + diff.delta);
        break;
    }
  }
}
