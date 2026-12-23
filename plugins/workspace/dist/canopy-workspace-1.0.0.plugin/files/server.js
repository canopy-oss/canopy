//#region ../../canopy-plugin/ts/generated.ts
const RpcCode = {
	InvalidArgument: "invalid_argument",
	NotFound: "not_found",
	Conflict: "conflict",
	PermissionDenied: "permission_denied",
	Unimplemented: "unimplemented",
	Internal: "internal"
};

//#endregion
//#region ../../canopy-plugin/ts/server.ts
/**
* Canopy QuickJS server plugin SDK: decorator-driven service classes, DTO schema
* metadata, runtime bindings, and typed RPC errors.
*
* Keeps zero UI/NSH dependencies so it runs cleanly in QuickJS.
*/
const reflectStore = /* @__PURE__ */ new WeakMap();
function getMetaMap(target, propertyKey, create) {
	let byKey = reflectStore.get(target);
	if (!byKey) {
		if (!create) return void 0;
		byKey = /* @__PURE__ */ new Map();
		reflectStore.set(target, byKey);
	}
	let byMetaKey = byKey.get(propertyKey);
	if (!byMetaKey) {
		if (!create) return void 0;
		byMetaKey = /* @__PURE__ */ new Map();
		byKey.set(propertyKey, byMetaKey);
	}
	return byMetaKey;
}
const reflectObj = Reflect;
if (typeof reflectObj.defineMetadata !== "function") reflectObj.defineMetadata = (key, value, target, propertyKey) => {
	getMetaMap(target, propertyKey, true).set(key, value);
};
if (typeof reflectObj.getMetadata !== "function") reflectObj.getMetadata = (key, target, propertyKey) => {
	return getMetaMap(target, propertyKey, false)?.get(key);
};
if (typeof reflectObj.metadata !== "function") reflectObj.metadata = (key, value) => (target, propertyKey) => {
	reflectObj.defineMetadata(key, value, target, propertyKey);
};
const dtoFields = /* @__PURE__ */ new WeakMap();
const eventDefs = /* @__PURE__ */ new WeakMap();
const rpcMethods = /* @__PURE__ */ new WeakMap();
const rpcParams = /* @__PURE__ */ new WeakMap();
const serviceMetaMap = /* @__PURE__ */ new WeakMap();
function parseParamNames(fn) {
	const source = fn.toString().replace(/\/\*[\s\S]*?\*\//g, "").replace(/\/\/[^\n]*/g, "");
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
	const parts = [];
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
		} else current += ch;
	}
	if (current.trim()) parts.push(current.trim());
	return parts.map((raw, idx) => {
		const withoutDefault = raw.split("=")[0].trim().replace(/^\.\.\./, "");
		const match = /^[A-Za-z_$][A-Za-z0-9_$]*/.exec(withoutDefault);
		return match ? match[0] : `arg${idx}`;
	});
}
function constructorToSchema(ctor, description, options = {}) {
	const target = options.type ?? ctor;
	const base = {};
	if (description) base.description = description;
	if (options.format !== void 0) base.format = options.format;
	if (options.minimum !== void 0) base.minimum = options.minimum;
	if (options.maximum !== void 0) base.maximum = options.maximum;
	if (options.minLength !== void 0) base.minLength = options.minLength;
	if (options.maxLength !== void 0) base.maxLength = options.maxLength;
	if (options.pattern !== void 0) base.pattern = options.pattern;
	if (options.enum !== void 0) base.enum = options.enum;
	if (target === String) return {
		type: "string",
		...base
	};
	if (target === Number) return {
		type: options.integer ? "integer" : "number",
		...base
	};
	if (target === Boolean) return {
		type: "boolean",
		...base
	};
	if (target === Array || options.items) return {
		type: "array",
		items: options.items ? constructorToSchema(options.items) : {
			type: "object",
			additionalProperties: true
		},
		...base
	};
	if (typeof target === "function" && target.prototype) {
		const fields = dtoFields.get(target.prototype);
		if (fields && fields.length > 0) {
			const properties = {};
			const required = [];
			for (const f of fields) {
				properties[f.name] = constructorToSchema(f.designType, f.description, f.options);
				if (!f.options.optional) required.push(f.name);
			}
			return {
				type: "object",
				...base,
				properties,
				...required.length > 0 ? { required } : {},
				additionalProperties: false
			};
		}
	}
	return {
		type: "object",
		additionalProperties: true,
		...base
	};
}
function registerField(target, propertyKey, description, options = {}) {
	const name = String(propertyKey);
	const designType = reflectObj.getMetadata?.("design:type", target, propertyKey);
	let list = dtoFields.get(target);
	if (!list) {
		list = [];
		dtoFields.set(target, list);
	}
	list.push({
		name,
		description,
		options,
		designType
	});
}
/** Marks a required DTO class property for JSON Schema generation. */
function field(description, options) {
	return (target, propertyKey) => {
		registerField(target, propertyKey, description, options);
	};
}
/** Marks an optional DTO class property for JSON Schema generation. */
function optional(description, options) {
	return (target, propertyKey) => {
		registerField(target, propertyKey, description, {
			...options,
			optional: true
		});
	};
}
/** Annotates an individual `@rpc` method parameter with a description or schema constraints. */
function param(description, options = {}) {
	return (target, propertyKey, parameterIndex) => {
		if (propertyKey === void 0) return;
		const methodName = String(propertyKey);
		let byMethod = rpcParams.get(target);
		if (!byMethod) {
			byMethod = /* @__PURE__ */ new Map();
			rpcParams.set(target, byMethod);
		}
		let list = byMethod.get(methodName);
		if (!list) {
			list = [];
			byMethod.set(methodName, list);
		}
		list.push({
			index: parameterIndex,
			description,
			options
		});
	};
}
/** Marks a `CanopyPlugin` class method as an exposed RPC endpoint. */
function rpc(description) {
	return (target, propertyKey, descriptor) => {
		const name = String(propertyKey);
		const fn = descriptor.value;
		const paramTypes = reflectObj.getMetadata?.("design:paramtypes", target, propertyKey) ?? [];
		const paramNames = typeof fn === "function" ? parseParamNames(fn) : [];
		let list = rpcMethods.get(target);
		if (!list) {
			list = [];
			rpcMethods.set(target, list);
		}
		list.push({
			name,
			description,
			paramNames,
			paramTypes
		});
	};
}
/** Marks a property on an events descriptor class as an event emitted by the plugin. */
function event(description) {
	return (target, propertyKey) => {
		const name = String(propertyKey);
		let list = eventDefs.get(target);
		if (!list) {
			list = [];
			eventDefs.set(target, list);
		}
		list.push({
			name,
			description
		});
	};
}
/** Attaches service-level metadata, config schema class, and events class to a `CanopyPlugin` subclass. */
function service(description, options) {
	return (target) => {
		serviceMetaMap.set(target, {
			description,
			config: options?.config,
			events: options?.events
		});
	};
}
/** Application-level RPC error returned by plugin server handlers. */
var CanopyError = class CanopyError {
	code;
	message;
	details;
	constructor(code, message, details) {
		this.code = code;
		this.message = message;
		this.details = details;
	}
	static invalidArgument(message, details) {
		return new CanopyError(RpcCode.InvalidArgument, message, details);
	}
	static notFound(message, details) {
		return new CanopyError(RpcCode.NotFound, message, details);
	}
	static conflict(message, details) {
		return new CanopyError(RpcCode.Conflict, message, details);
	}
	static permissionDenied(message, details) {
		return new CanopyError(RpcCode.PermissionDenied, message, details);
	}
	static unimplemented(message, details) {
		return new CanopyError(RpcCode.Unimplemented, message, details);
	}
	static internal(message, details) {
		return new CanopyError(RpcCode.Internal, message, details);
	}
};
/**
* Base class for Canopy QuickJS server plugins.
*
* Subclasses annotate RPC methods with `@rpc(...)` and optional service metadata with `@service(...)`.
* The QuickJS executor invokes `static describe()` and `static invoke(ctx, name, args)` directly on
* the default-exported subclass.
*/
var CanopyPlugin = class {
	tenantId;
	userId;
	instanceId;
	config;
	runtime;
	_emitEvent;
	constructor(ctx) {
		this.tenantId = ctx.tenantId;
		this.userId = ctx.userId;
		this.instanceId = ctx.instanceId;
		this.config = ctx.config;
		this.runtime = ctx.runtime;
		this._emitEvent = ctx.emitEvent;
	}
	emitEvent(name, payload, access) {
		this._emitEvent(name, payload, access);
	}
	static describe() {
		const meta = serviceMetaMap.get(this);
		const methods = rpcMethods.get(this.prototype) ?? [];
		const paramsByMethod = rpcParams.get(this.prototype);
		const configSchema = meta?.config ? constructorToSchema(meta.config) : void 0;
		const events = meta?.events ? (eventDefs.get(meta.events.prototype) ?? []).map((entry) => ({
			name: entry.name,
			...entry.description ? { description: entry.description } : {}
		})) : [];
		return {
			...meta?.description ? { description: meta.description } : {},
			...configSchema ? { config_schema: configSchema } : {},
			methods: methods.map((method) => {
				const annotations = paramsByMethod?.get(method.name) ?? [];
				const byIndex = new Map(annotations.map((entry) => [entry.index, entry]));
				const properties = {};
				const required = [];
				const count = Math.max(method.paramNames.length, method.paramTypes.length);
				for (let i = 0; i < count; i++) {
					const paramName = method.paramNames[i] ?? `arg${i}`;
					const annotation = byIndex.get(i);
					properties[paramName] = constructorToSchema(method.paramTypes[i], annotation?.description, annotation?.options);
					if (!annotation?.options.optional) required.push(paramName);
				}
				return {
					name: method.name,
					...method.description ? { description: method.description } : {},
					input_schema: {
						type: "object",
						properties,
						...required.length > 0 ? { required } : {}
					}
				};
			}),
			...events.length > 0 ? { events } : {}
		};
	}
	static async invoke(ctx, name, args) {
		const method = (rpcMethods.get(this.prototype) ?? []).find((entry) => entry.name === name);
		if (!method) throw CanopyError.unimplemented(`unknown method: ${name}`);
		const instance = new this(ctx);
		const handler = instance[name];
		if (typeof handler !== "function") throw CanopyError.unimplemented(`unknown method: ${name}`);
		let callArgs;
		if (Array.isArray(args)) callArgs = args;
		else if (args && typeof args === "object") {
			const record = args;
			callArgs = method.paramNames.map((paramName) => record[paramName]);
		} else callArgs = [];
		return await handler.apply(instance, callArgs);
	}
};

//#endregion
//#region \0@oxc-project+runtime@0.153.0/helpers/esm/decorateMetadata.js
function __decorateMetadata(k, v) {
	if (typeof Reflect === "object" && typeof Reflect.metadata === "function") return Reflect.metadata(k, v);
}

//#endregion
//#region \0@oxc-project+runtime@0.153.0/helpers/esm/decorate.js
function __decorate(decorators, target, key, desc) {
	var c = arguments.length, r = c < 3 ? target : desc === null ? desc = Object.getOwnPropertyDescriptor(target, key) : desc, d;
	if (typeof Reflect === "object" && typeof Reflect.decorate === "function") r = Reflect.decorate(decorators, target, key, desc);
	else for (var i = decorators.length - 1; i >= 0; i--) if (d = decorators[i]) r = (c < 3 ? d(r) : c > 3 ? d(target, key, r) : d(target, key)) || r;
	return c > 3 && r && Object.defineProperty(target, key, r), r;
}

//#endregion
//#region \0@oxc-project+runtime@0.153.0/helpers/esm/decorateParam.js
function __decorateParam(paramIndex, decorator) {
	return function(target, key) {
		decorator(target, key, paramIndex);
	};
}

//#endregion
//#region src/service.ts
var AllowedWorkspacePlugin = class {
	name;
	version;
	label;
	config;
};
__decorate([field("Plugin identifier (namespace/name)"), __decorateMetadata("design:type", String)], AllowedWorkspacePlugin.prototype, "name", void 0);
__decorate([field("Plugin version"), __decorateMetadata("design:type", String)], AllowedWorkspacePlugin.prototype, "version", void 0);
__decorate([optional("Human-readable label"), __decorateMetadata("design:type", String)], AllowedWorkspacePlugin.prototype, "label", void 0);
__decorate([optional("Default configuration passed when creating this child plugin"), __decorateMetadata("design:type", typeof Record === "undefined" ? Object : Record)], AllowedWorkspacePlugin.prototype, "config", void 0);
var InitialWorkspacePlugin = class {
	name;
	version;
	title;
	pinned;
	config;
};
__decorate([field("Plugin identifier (namespace/name)"), __decorateMetadata("design:type", String)], InitialWorkspacePlugin.prototype, "name", void 0);
__decorate([field("Plugin version"), __decorateMetadata("design:type", String)], InitialWorkspacePlugin.prototype, "version", void 0);
__decorate([field("Initial display title"), __decorateMetadata("design:type", String)], InitialWorkspacePlugin.prototype, "title", void 0);
__decorate([optional("Whether this initial entry is pinned and cannot be deleted"), __decorateMetadata("design:type", Boolean)], InitialWorkspacePlugin.prototype, "pinned", void 0);
__decorate([optional("Configuration passed when creating this initial child plugin"), __decorateMetadata("design:type", typeof Record === "undefined" ? Object : Record)], InitialWorkspacePlugin.prototype, "config", void 0);
var WorkspaceConfig = class {
	layout;
	initial_plugins;
	plugins;
};
__decorate([optional("Container layout style", { enum: ["sidebar", "tabs"] }), __decorateMetadata("design:type", Object)], WorkspaceConfig.prototype, "layout", void 0);
__decorate([optional("Child plugins created automatically when this workspace is first opened", { items: InitialWorkspacePlugin }), __decorateMetadata("design:type", Array)], WorkspaceConfig.prototype, "initial_plugins", void 0);
__decorate([optional("Plugin types allowed in this workspace", { items: AllowedWorkspacePlugin }), __decorateMetadata("design:type", Array)], WorkspaceConfig.prototype, "plugins", void 0);
var WorkspaceEvents = class {
	"workspace.entry_created";
	"workspace.entry_deleted";
};
__decorate([event("Emitted when a new child plugin instance is created"), __decorateMetadata("design:type", Object)], WorkspaceEvents.prototype, "workspace.entry_created", void 0);
__decorate([event("Emitted when a child plugin instance is deleted"), __decorateMetadata("design:type", Object)], WorkspaceEvents.prototype, "workspace.entry_deleted", void 0);
const MAX_WORKSPACES = 100;
function toEntry(instance) {
	return {
		name: typeof instance.metadata?.title === "string" && instance.metadata.title.length > 0 ? instance.metadata.title : instance.plugin.name,
		pinned: instance.metadata?.pinned === true,
		plugin: {
			instance_id: instance.id,
			name: instance.plugin.name,
			version: instance.plugin.version
		},
		created_at: instance.createdAt
	};
}
let WorkspaceService = class WorkspaceService extends CanopyPlugin {
	async workspace_layout() {
		return this.config?.layout === "tabs" ? "tabs" : "sidebar";
	}
	async allowed_workspace_plugins() {
		return Array.isArray(this.config?.plugins) ? this.config.plugins : [];
	}
	async list_workspaces() {
		const page = await this.runtime.listChildren({ limit: MAX_WORKSPACES });
		if (page.children.length === 0 && Array.isArray(this.config?.initial_plugins) && this.config.initial_plugins.length > 0) {
			const createdEntries = [];
			for (const initial of this.config.initial_plugins) {
				const entry = toEntry(await this.runtime.createInstance({
					plugin: {
						name: initial.name,
						version: initial.version
					},
					config: initial.config ?? {},
					metadata: {
						title: initial.title,
						pinned: initial.pinned === true
					}
				}));
				this.emitEvent("workspace.entry_created", entry);
				createdEntries.push(entry);
			}
			return createdEntries;
		}
		return page.children.map(toEntry);
	}
	async create(name, plugin_name, plugin_version, template_label) {
		const trimmed = name.trim();
		if (trimmed.length === 0 || trimmed.length > 100) throw CanopyError.invalidArgument("invalid workspace entry name");
		const allowedPlugins = Array.isArray(this.config?.plugins) ? this.config.plugins : [];
		const matched = allowedPlugins.find((plugin) => plugin.name === plugin_name && plugin.version === plugin_version && (template_label === void 0 || plugin.label === template_label)) ?? allowedPlugins.find((plugin) => plugin.name === plugin_name && plugin.version === plugin_version);
		if (!matched) throw CanopyError.permissionDenied("plugin is not allowed in this workspace");
		const entry = toEntry(await this.runtime.createInstance({
			plugin: {
				name: plugin_name,
				version: plugin_version
			},
			config: matched.config ?? {},
			metadata: {
				title: trimmed,
				pinned: false
			}
		}));
		this.emitEvent("workspace.entry_created", entry);
		return entry;
	}
	async delete(instance_id) {
		if (!instance_id) throw CanopyError.invalidArgument("invalid entry id");
		if ((await this.runtime.getChildInstance(instance_id))?.metadata?.pinned === true) throw CanopyError.permissionDenied("cannot delete a pinned workspace entry");
		const deleted = await this.runtime.deleteChildInstance(instance_id);
		if (!deleted) return null;
		const entry = toEntry(deleted);
		this.emitEvent("workspace.entry_deleted", entry);
		return entry;
	}
};
__decorate([
	rpc("Get the configured layout mode for this workspace (sidebar or tabs)"),
	__decorateMetadata("design:type", Function),
	__decorateMetadata("design:paramtypes", []),
	__decorateMetadata("design:returntype", Promise)
], WorkspaceService.prototype, "workspace_layout", null);
__decorate([
	rpc("List plugin types allowed in this workspace"),
	__decorateMetadata("design:type", Function),
	__decorateMetadata("design:paramtypes", []),
	__decorateMetadata("design:returntype", Promise)
], WorkspaceService.prototype, "allowed_workspace_plugins", null);
__decorate([
	rpc("List child plugin instances in this workspace"),
	__decorateMetadata("design:type", Function),
	__decorateMetadata("design:paramtypes", []),
	__decorateMetadata("design:returntype", Promise)
], WorkspaceService.prototype, "list_workspaces", null);
__decorate([
	rpc("Create a new child plugin instance"),
	__decorateParam(0, param("Display name for the workspace entry")),
	__decorateParam(1, param("Plugin name")),
	__decorateParam(2, param("Plugin version")),
	__decorateParam(3, param("Optional template label when multiple templates share a plugin identity", { optional: true })),
	__decorateMetadata("design:type", Function),
	__decorateMetadata("design:paramtypes", [
		String,
		String,
		String,
		String
	]),
	__decorateMetadata("design:returntype", Promise)
], WorkspaceService.prototype, "create", null);
__decorate([
	rpc("Delete a child plugin instance by ID"),
	__decorateParam(0, param("Child plugin instance ID")),
	__decorateMetadata("design:type", Function),
	__decorateMetadata("design:paramtypes", [String]),
	__decorateMetadata("design:returntype", Promise)
], WorkspaceService.prototype, "delete", null);
WorkspaceService = __decorate([service("Workspace container managing child plugin instances in a sidebar or tab bar", {
	config: WorkspaceConfig,
	events: WorkspaceEvents
})], WorkspaceService);
var service_default = WorkspaceService;

//#endregion
export { AllowedWorkspacePlugin, InitialWorkspacePlugin, WorkspaceConfig, WorkspaceEvents, service_default as default };