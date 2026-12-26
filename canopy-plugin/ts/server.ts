/**
 * Canopy QuickJS server plugin SDK: decorator-driven service classes, DTO schema
 * metadata, runtime bindings, and typed RPC errors.
 *
 * Keeps zero UI/NSH dependencies so it runs cleanly in QuickJS.
 */

import {
  RpcCode,
  type AccessPolicyWire,
  type AcpEventSubscriptionWire,
  type ChildCursorWire,
  type ChildPageWire,
  type ChildQueryRequest,
  type CompositeKeyWire,
  type CreateLiveObjectRequest,
  type GetOrCreateLiveObjectRequest,
  type InstalledPluginWire,
  type LiveObjectCursorWire,
  type LiveObjectPageWire,
  type LiveObjectQueryRequest,
  type LiveObjectRecordWire,
  type LiveObjectRefWire,
  type LiveObjectSnapshotWire,
  type LiveOp,
  type MutateLiveObjectResponse,
  type NewAgentSessionRequest,
  type NewPluginInstanceRequest,
  type ObjectCursorWire,
  type ObjectPageWire,
  type ObjectQueryRequest,
  type PluginInstanceRecord,
  type PutObjectRequest,
  type QueryDirection,
  type RangeFilterWire,
  type RpcCodeValue,
  type StoredObjectWire,
  type UserCursorWire,
  type UserKindWire,
  type UserPageWire,
  type UserProfileWire,
  type UserQueryRequest,
  type UserRoleWire,
  type UserStatusWire,
} from "./generated";

export {
  RpcCode,
  type AccessPolicyWire as AccessPolicy,
  type AcpEventSubscriptionWire as AcpEventSubscription,
  type ChildCursorWire as ChildCursor,
  type ChildPageWire as ChildPage,
  type ChildQueryRequest as ChildQuery,
  type CompositeKeyWire as CompositeKey,
  type CreateLiveObjectRequest,
  type GetOrCreateLiveObjectRequest,
  type InstalledPluginWire as InstalledPlugin,
  type LiveObjectCursorWire as LiveObjectCursor,
  type LiveObjectPageWire as LiveObjectPage,
  type LiveObjectQueryRequest as LiveObjectQuery,
  type LiveObjectRecordWire as LiveObjectRecord,
  type LiveObjectRefWire as LiveObjectRef,
  type LiveObjectSnapshotWire as LiveObjectSnapshot,
  type LiveOp as LiveOp,
  type MutateLiveObjectResponse,
  type NewAgentSessionRequest as NewAgentSession,
  type NewPluginInstanceRequest,
  type ObjectCursorWire as ObjectCursor,
  type ObjectPageWire,
  type ObjectQueryRequest as ObjectQuery,
  type PluginInstanceRecord,
  type PutObjectRequest,
  type QueryDirection,
  type RangeFilterWire as RangeFilter,
  type RpcCodeValue,
  type UserCursorWire as UserCursor,
  type UserKindWire as UserKind,
  type UserPageWire as UserPage,
  type UserProfileWire as UserProfile,
  type UserQueryRequest as UserQuery,
  type UserRoleWire as UserRole,
  type UserStatusWire as UserStatus,
};

// Minimal Reflect.metadata shim so `emitDecoratorMetadata` works in QuickJS with zero dependencies.
const reflectStore = new WeakMap<object, Map<string | symbol | undefined, Map<unknown, unknown>>>();

function getMetaMap(target: object, propertyKey: string | symbol | undefined, create: boolean) {
  let byKey = reflectStore.get(target);

  if (!byKey) {
    if (!create) return undefined;
    byKey = new Map();
    reflectStore.set(target, byKey);
  }

  let byMetaKey = byKey.get(propertyKey);

  if (!byMetaKey) {
    if (!create) return undefined;
    byMetaKey = new Map();
    byKey.set(propertyKey, byMetaKey);
  }

  return byMetaKey;
}

const reflectObj = Reflect as typeof Reflect & {
  metadata?: (key: unknown, value: unknown) => (target: object, propertyKey?: string | symbol) => void;
  getMetadata?: (key: unknown, target: object, propertyKey?: string | symbol) => unknown;
  defineMetadata?: (key: unknown, value: unknown, target: object, propertyKey?: string | symbol) => void;
};

if (typeof reflectObj.defineMetadata !== "function") {
  reflectObj.defineMetadata = (key, value, target, propertyKey) => {
    getMetaMap(target, propertyKey, true)!.set(key, value);
  };
}

if (typeof reflectObj.getMetadata !== "function") {
  reflectObj.getMetadata = (key, target, propertyKey) => {
    return getMetaMap(target, propertyKey, false)?.get(key);
  };
}

if (typeof reflectObj.metadata !== "function") {
  reflectObj.metadata = (key, value) => (target, propertyKey) => {
    reflectObj.defineMetadata!(key, value, target, propertyKey);
  };
}

export interface JsonSchema {
  type: string;
  description?: string;
  format?: string;
  minimum?: number;
  maximum?: number;
  minLength?: number;
  maxLength?: number;
  pattern?: string;
  properties?: Record<string, JsonSchema>;
  required?: string[];
  additionalProperties?: boolean;
  enum?: string[];
  items?: JsonSchema;
}

export type TypeConstructor =
  | StringConstructor
  | NumberConstructor
  | BooleanConstructor
  | ObjectConstructor
  | ArrayConstructor
  | (abstract new (...args: any[]) => any);

export interface SchemaOptions {
  /** Marks a numeric field or parameter as an integer (`type: "integer"`). */
  integer?: boolean;
  /** Marks the field or parameter as optional (omitted from `required`). */
  optional?: boolean;
  /** Element constructor for array fields or parameters (e.g. `String` or a DTO class). */
  items?: TypeConstructor;
  /** Explicit JSON Schema format (e.g. `"uuid"`, `"date-time"`). */
  format?: string;
  minimum?: number;
  maximum?: number;
  minLength?: number;
  maxLength?: number;
  pattern?: string;
  enum?: string[];
  /** Explicit type constructor override when TypeScript metadata emits `Object`. */
  type?: TypeConstructor;
}

interface FieldMeta {
  name: string;
  description?: string;
  options: SchemaOptions;
  designType?: unknown;
}

interface ParamMeta {
  index: number;
  description?: string;
  options: SchemaOptions;
}

interface MethodMeta {
  name: string;
  description?: string;
  paramNames: string[];
  paramTypes: unknown[];
}

interface EventMeta {
  name: string;
  description?: string;
}

interface ServiceMeta {
  description?: string;
  config?: abstract new (...args: any[]) => any;
  events?: abstract new (...args: any[]) => any;
}

const dtoFields = new WeakMap<object, FieldMeta[]>();
const eventDefs = new WeakMap<object, EventMeta[]>();
const rpcMethods = new WeakMap<object, MethodMeta[]>();
const rpcParams = new WeakMap<object, Map<string, ParamMeta[]>>();
const serviceMetaMap = new WeakMap<Function, ServiceMeta>();

function parseParamNames(fn: Function): string[] {
  const source = fn
    .toString()
    .replace(/\/\*[\s\S]*?\*\//g, "")
    .replace(/\/\/[^\n]*/g, "");

  const start = source.indexOf("(");
  if (start === -1) return [];

  let depth = 0;
  let end = -1;

  for (let i = start; i < source.length; i++) {
    const ch = source[i];
    if (ch === "(") depth++;
    else if (ch === ")") {
      depth--;
      if (depth === 0) {
        end = i;
        break;
      }
    }
  }

  if (end === -1) return [];

  const inner = source.slice(start + 1, end).trim();
  if (!inner) return [];

  const parts: string[] = [];
  let current = "";
  let paren = 0;
  let brace = 0;
  let bracket = 0;

  for (const ch of inner) {
    if (ch === "(") paren++;
    else if (ch === ")") paren--;
    else if (ch === "{") brace++;
    else if (ch === "}") brace--;
    else if (ch === "[") bracket++;
    else if (ch === "]") bracket--;

    if (ch === "," && paren === 0 && brace === 0 && bracket === 0) {
      parts.push(current.trim());
      current = "";
    } else {
      current += ch;
    }
  }

  if (current.trim()) {
    parts.push(current.trim());
  }

  return parts.map((raw, idx) => {
    const withoutDefault = raw.split("=")[0].trim().replace(/^\.\.\./, "");
    const match = /^[A-Za-z_$][A-Za-z0-9_$]*/.exec(withoutDefault);
    return match ? match[0] : `arg${idx}`;
  });
}

function constructorToSchema(ctor: unknown, description?: string, options: SchemaOptions = {}): JsonSchema {
  const target = options.type ?? ctor;
  const base: Partial<JsonSchema> = {};

  if (description) base.description = description;
  if (options.format !== undefined) base.format = options.format;
  if (options.minimum !== undefined) base.minimum = options.minimum;
  if (options.maximum !== undefined) base.maximum = options.maximum;
  if (options.minLength !== undefined) base.minLength = options.minLength;
  if (options.maxLength !== undefined) base.maxLength = options.maxLength;
  if (options.pattern !== undefined) base.pattern = options.pattern;
  if (options.enum !== undefined) base.enum = options.enum;

  if (target === String) {
    return { type: "string", ...base };
  }

  if (target === Number) {
    return { type: options.integer ? "integer" : "number", ...base };
  }

  if (target === Boolean) {
    return { type: "boolean", ...base };
  }

  if (target === Array || options.items) {
    return {
      type: "array",
      items: options.items ? constructorToSchema(options.items) : { type: "object", additionalProperties: true },
      ...base,
    };
  }

  if (typeof target === "function" && target.prototype) {
    const fields = dtoFields.get(target.prototype);

    if (fields && fields.length > 0) {
      const properties: Record<string, JsonSchema> = {};
      const required: string[] = [];

      for (const f of fields) {
        properties[f.name] = constructorToSchema(f.designType, f.description, f.options);

        if (!f.options.optional) {
          required.push(f.name);
        }
      }

      return {
        type: "object",
        ...base,
        properties,
        ...(required.length > 0 ? { required } : {}),
        additionalProperties: false,
      };
    }
  }

  return { type: "object", additionalProperties: true, ...base };
}

function registerField(
  target: object,
  propertyKey: string | symbol,
  description?: string,
  options: SchemaOptions = {},
): void {
  const name = String(propertyKey);
  const designType = reflectObj.getMetadata?.("design:type", target, propertyKey);
  let list = dtoFields.get(target);

  if (!list) {
    list = [];
    dtoFields.set(target, list);
  }

  list.push({ name, description, options, designType });
}

/** Marks a required DTO class property for JSON Schema generation. */
export function field(description?: string, options?: SchemaOptions): PropertyDecorator {
  return (target, propertyKey) => {
    registerField(target, propertyKey, description, options);
  };
}

/** Marks an optional DTO class property for JSON Schema generation. */
export function optional(description?: string, options?: SchemaOptions): PropertyDecorator {
  return (target, propertyKey) => {
    registerField(target, propertyKey, description, { ...options, optional: true });
  };
}

/** Annotates an individual `@rpc` method parameter with a description or schema constraints. */
export function param(description?: string, options: SchemaOptions = {}): ParameterDecorator {
  return (target, propertyKey, parameterIndex) => {
    if (propertyKey === undefined) return;
    const methodName = String(propertyKey);
    let byMethod = rpcParams.get(target);

    if (!byMethod) {
      byMethod = new Map();
      rpcParams.set(target, byMethod);
    }

    let list = byMethod.get(methodName);

    if (!list) {
      list = [];
      byMethod.set(methodName, list);
    }

    list.push({ index: parameterIndex, description, options });
  };
}

/** Marks a `CanopyPlugin` class method as an exposed RPC endpoint. */
export function rpc(description?: string): MethodDecorator {
  return (target, propertyKey, descriptor) => {
    const name = String(propertyKey);
    const fn = descriptor.value as unknown as Function;
    const paramTypes = (reflectObj.getMetadata?.("design:paramtypes", target, propertyKey) as unknown[]) ?? [];
    const paramNames = typeof fn === "function" ? parseParamNames(fn) : [];

    let list = rpcMethods.get(target);

    if (!list) {
      list = [];
      rpcMethods.set(target, list);
    }

    list.push({ name, description, paramNames, paramTypes });
  };
}

/** Marks a property on an events descriptor class as an event emitted by the plugin. */
export function event(description?: string): PropertyDecorator {
  return (target, propertyKey) => {
    const name = String(propertyKey);
    let list = eventDefs.get(target);

    if (!list) {
      list = [];
      eventDefs.set(target, list);
    }

    list.push({ name, description });
  };
}

export interface ServiceOptions<Config extends object = any, Events extends object = any> {
  config?: abstract new (...args: any[]) => Config;
  events?: abstract new (...args: any[]) => Events;
}

/** Attaches service-level metadata, config schema class, and events class to a `CanopyPlugin` subclass. */
export function service<Config extends object = any, Events extends object = any>(
  description?: string,
  options?: ServiceOptions<Config, Events>,
): <
  T extends abstract new (
    ...args: any[]
  ) => {
    readonly __config?: Config;
    readonly __events?: Events;
  },
>(
  target: T,
) => void {
  return (target) => {
    serviceMetaMap.set(target, {
      description,
      config: options?.config,
      events: options?.events,
    });
  };
}

export interface StoredObject<T = unknown> extends Omit<StoredObjectWire, "value"> {
  value: T;
}

export interface ObjectPage<T = unknown> {
  objects: StoredObject<T>[];
  next: ObjectCursorWire | null;
}

export interface PluginManifestWire {
  description?: string | null;
  config_schema?: JsonSchema | null;
}

export interface CanopyRuntime {
  putObject<T = unknown>(input: {
    key: CompositeKeyWire;
    value: T;
  }): Promise<StoredObject<T>>;
  getObject<T = unknown>(key: CompositeKeyWire): Promise<StoredObject<T> | null>;
  queryObjects<T = unknown>(query: ObjectQueryRequest): Promise<ObjectPage<T>>;
  deleteObject<T = unknown>(key: CompositeKeyWire): Promise<StoredObject<T> | null>;
  createInstance(input: NewPluginInstanceRequest): Promise<PluginInstanceRecord>;
  listChildren(query: ChildQueryRequest): Promise<ChildPageWire>;
  getChildInstance(id: string): Promise<PluginInstanceRecord | null>;
  deleteChildInstance(id: string): Promise<PluginInstanceRecord | null>;
  updateMetadata(patch: Record<string, unknown>): Promise<PluginInstanceRecord>;
  updateChildConfig(id: string, patch: Record<string, unknown>): Promise<PluginInstanceRecord>;
  updateChildAccessPolicy(
    id: string,
    policy: AccessPolicyWire,
  ): Promise<PluginInstanceRecord>;
  createAgentSession(session: NewAgentSessionRequest): Promise<string>;
  getUser(id: string): Promise<UserProfileWire | null>;
  getUsers(ids: string[]): Promise<UserProfileWire[]>;
  listUsers(query?: UserQueryRequest): Promise<UserPageWire>;
  describePlugin(name: string): Promise<PluginManifestWire | null>;
  listInstalledPlugins(): Promise<InstalledPluginWire[]>;
  createLiveObject(input: CreateLiveObjectRequest): Promise<LiveObjectRecordWire>;
  getOrCreateLiveObject(input: GetOrCreateLiveObjectRequest): Promise<LiveObjectRecordWire>;
  getLiveObject(ref: LiveObjectRefWire): Promise<LiveObjectRecordWire | null>;
  listLiveObjects(query: LiveObjectQueryRequest): Promise<LiveObjectPageWire>;
  deleteLiveObject(id: string): Promise<LiveObjectRecordWire | null>;
  readLiveObject<T = unknown>(
    id: string,
  ): Promise<(Omit<LiveObjectSnapshotWire, "value"> & { value: T }) | null>;
  mutateLiveObject(id: string, ops: LiveOp[]): Promise<MutateLiveObjectResponse>;
}

export interface RpcContext<Config = Record<string, unknown>> {
  tenantId: string;
  userId: string;
  instanceId: string;
  config: Config;
  runtime: CanopyRuntime;
  emitEvent(name: string, payload: unknown, access?: AccessPolicyWire): void;
}

/** Application-level RPC error returned by plugin server handlers. */
export class CanopyError {
  constructor(
    public readonly code: RpcCodeValue,
    public readonly message: string,
    public readonly details?: unknown,
  ) {}

  static invalidArgument(message: string, details?: unknown) {
    return new CanopyError(RpcCode.InvalidArgument, message, details);
  }

  static notFound(message: string, details?: unknown) {
    return new CanopyError(RpcCode.NotFound, message, details);
  }

  static conflict(message: string, details?: unknown) {
    return new CanopyError(RpcCode.Conflict, message, details);
  }

  static permissionDenied(message: string, details?: unknown) {
    return new CanopyError(RpcCode.PermissionDenied, message, details);
  }

  static unimplemented(message: string, details?: unknown) {
    return new CanopyError(RpcCode.Unimplemented, message, details);
  }

  static internal(message: string, details?: unknown) {
    return new CanopyError(RpcCode.Internal, message, details);
  }
}

export interface CanopyPluginSpec {
  config?: object;
  events?: object;
}

export type PluginConfig<Spec extends CanopyPluginSpec> = Spec extends { config: infer C }
  ? C
  : Record<string, unknown>;

export type PluginEvents<Spec extends CanopyPluginSpec> = Spec extends { events: infer E }
  ? E
  : Record<string, unknown>;

/**
 * Base class for Canopy QuickJS server plugins.
 *
 * Subclasses annotate RPC methods with `@rpc(...)` and optional service metadata with `@service(...)`.
 * The QuickJS executor invokes `static describe()` and `static invoke(ctx, name, args)` directly on
 * the default-exported subclass.
 */
export abstract class CanopyPlugin<Spec extends CanopyPluginSpec = {}> {
  declare readonly __config?: PluginConfig<Spec>;
  declare readonly __events?: PluginEvents<Spec>;
  protected readonly tenantId: string;
  protected readonly userId: string;
  protected readonly instanceId: string;
  protected readonly config: PluginConfig<Spec>;
  protected readonly runtime: CanopyRuntime;
  private readonly _emitEvent: RpcContext<PluginConfig<Spec>>["emitEvent"];

  constructor(ctx: RpcContext<PluginConfig<Spec>>) {
    this.tenantId = ctx.tenantId;
    this.userId = ctx.userId;
    this.instanceId = ctx.instanceId;
    this.config = ctx.config;
    this.runtime = ctx.runtime;
    this._emitEvent = ctx.emitEvent;
  }

  protected emitEvent<K extends keyof PluginEvents<Spec> & string>(
    name: K,
    payload: PluginEvents<Spec>[K],
    access?: AccessPolicyWire,
  ): void {
    this._emitEvent(name, payload, access);
  }

  static describe(this: new (ctx: RpcContext<any>) => CanopyPlugin<any>) {
    const meta = serviceMetaMap.get(this);
    const methods = rpcMethods.get(this.prototype) ?? [];
    const paramsByMethod = rpcParams.get(this.prototype);
    const configSchema = meta?.config ? constructorToSchema(meta.config) : undefined;
    const events = meta?.events
      ? (eventDefs.get(meta.events.prototype) ?? []).map((entry) => ({
          name: entry.name,
          ...(entry.description ? { description: entry.description } : {}),
        }))
      : [];

    return {
      ...(meta?.description ? { description: meta.description } : {}),
      ...(configSchema ? { config_schema: configSchema } : {}),
      methods: methods.map((method) => {
        const annotations = paramsByMethod?.get(method.name) ?? [];
        const byIndex = new Map(annotations.map((entry) => [entry.index, entry]));
        const properties: Record<string, JsonSchema> = {};
        const required: string[] = [];

        const count = Math.max(method.paramNames.length, method.paramTypes.length);

        for (let i = 0; i < count; i++) {
          const paramName = method.paramNames[i] ?? `arg${i}`;
          const annotation = byIndex.get(i);

          properties[paramName] = constructorToSchema(
            method.paramTypes[i],
            annotation?.description,
            annotation?.options,
          );

          if (!annotation?.options.optional) {
            required.push(paramName);
          }
        }

        return {
          name: method.name,
          ...(method.description ? { description: method.description } : {}),
          input_schema: {
            type: "object",
            properties,
            ...(required.length > 0 ? { required } : {}),
          },
        };
      }),
      ...(events.length > 0 ? { events } : {}),
    };
  }

  static async invoke(
    this: new (ctx: RpcContext<any>) => CanopyPlugin<any>,
    ctx: RpcContext<any>,
    name: string,
    args: unknown,
  ): Promise<unknown> {
    const methods = rpcMethods.get(this.prototype) ?? [];
    const method = methods.find((entry) => entry.name === name);

    if (!method) {
      throw CanopyError.unimplemented(`unknown method: ${name}`);
    }

    const instance = new this(ctx) as unknown as Record<string, (...callArgs: unknown[]) => unknown>;
    const handler = instance[name];

    if (typeof handler !== "function") {
      throw CanopyError.unimplemented(`unknown method: ${name}`);
    }

    let callArgs: unknown[];

    if (Array.isArray(args)) {
      callArgs = args;
    } else if (args && typeof args === "object") {
      const record = args as Record<string, unknown>;
      callArgs = method.paramNames.map((paramName) => record[paramName]);
    } else {
      callArgs = [];
    }

    return await handler.apply(instance, callArgs);
  }
}
