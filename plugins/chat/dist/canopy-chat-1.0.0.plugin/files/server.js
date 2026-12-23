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
var AllowedTabPlugin = class {
	name;
	version;
	label;
	icon;
	config;
};
__decorate([field("Plugin identifier (namespace/name)"), __decorateMetadata("design:type", String)], AllowedTabPlugin.prototype, "name", void 0);
__decorate([field("Plugin version"), __decorateMetadata("design:type", String)], AllowedTabPlugin.prototype, "version", void 0);
__decorate([optional("Human-readable label"), __decorateMetadata("design:type", String)], AllowedTabPlugin.prototype, "label", void 0);
__decorate([optional("nsh-longbridge icon name for this tab"), __decorateMetadata("design:type", String)], AllowedTabPlugin.prototype, "icon", void 0);
__decorate([optional("Default configuration passed when creating this child tab plugin"), __decorateMetadata("design:type", typeof Record === "undefined" ? Object : Record)], AllowedTabPlugin.prototype, "config", void 0);
var ChatConfig = class {
	tab_plugins;
};
__decorate([optional("Plugin types allowed as extra tabs inside this chat channel", { items: AllowedTabPlugin }), __decorateMetadata("design:type", Array)], ChatConfig.prototype, "tab_plugins", void 0);
var ChatEvents = class {
	"chat.message_created";
	"chat.message_updated";
	"chat.message_deleted";
	"chat.reply_created";
	"chat.reply_updated";
	"chat.reply_deleted";
	"chat.thread_agent_prompt";
	"chat.agent_status_updated";
	"chat.tab_created";
	"chat.tab_deleted";
};
__decorate([event("Emitted when a top-level chat message is posted"), __decorateMetadata("design:type", Object)], ChatEvents.prototype, "chat.message_created", void 0);
__decorate([event("Emitted when a top-level chat message is edited, reacted to, or updated with thread metadata"), __decorateMetadata("design:type", Object)], ChatEvents.prototype, "chat.message_updated", void 0);
__decorate([event("Emitted when a top-level chat message is deleted"), __decorateMetadata("design:type", Object)], ChatEvents.prototype, "chat.message_deleted", void 0);
__decorate([event("Emitted when a reply is posted in a thread"), __decorateMetadata("design:type", Object)], ChatEvents.prototype, "chat.reply_created", void 0);
__decorate([event("Emitted when a thread reply is edited or reacted to"), __decorateMetadata("design:type", Object)], ChatEvents.prototype, "chat.reply_updated", void 0);
__decorate([event("Emitted when a thread reply is deleted"), __decorateMetadata("design:type", Object)], ChatEvents.prototype, "chat.reply_deleted", void 0);
__decorate([event("Emitted to wake an already-subscribed agent on a new human reply in a thread"), __decorateMetadata("design:type", Object)], ChatEvents.prototype, "chat.thread_agent_prompt", void 0);
__decorate([event("Emitted when an agent updates its progress status on a thread"), __decorateMetadata("design:type", Object)], ChatEvents.prototype, "chat.agent_status_updated", void 0);
__decorate([event("Emitted when a child plugin tab is added to this chat channel"), __decorateMetadata("design:type", Object)], ChatEvents.prototype, "chat.tab_created", void 0);
__decorate([event("Emitted when a child plugin tab is removed from this chat channel"), __decorateMetadata("design:type", Object)], ChatEvents.prototype, "chat.tab_deleted", void 0);
const MESSAGES_COLLECTION = "messages";
const AGENT_STATUS_COLLECTION = "agent_status";
const DEFAULT_PAGE_LIMIT = 50;
const MAX_PAGE_LIMIT = 100;
const MAX_BODY_LENGTH = 16e3;
const MAX_STATUS_SUMMARY_LENGTH = 240;
const MAX_STATUS_DETAIL_LENGTH = 2e3;
const MAX_EMOJI_LENGTH = 32;
const VALID_STATUS_STATES = /* @__PURE__ */ new Set([
	"thinking",
	"working",
	"done",
	"error"
]);
function newSortableId() {
	return `${String(Date.now()).padStart(16, "0")}-${crypto.randomUUID()}`;
}
function validateId(id, label) {
	if (typeof id !== "string" || id.length === 0 || id.length > 80 || !/^[a-zA-Z0-9_-]+$/.test(id)) throw CanopyError.invalidArgument(`invalid ${label}`);
	return id;
}
function validateBody(body) {
	if (typeof body !== "string") throw CanopyError.invalidArgument("message body must be a string");
	const trimmed = body.trim();
	if (trimmed.length === 0) throw CanopyError.invalidArgument("message body cannot be empty");
	if (trimmed.length > MAX_BODY_LENGTH) throw CanopyError.invalidArgument(`message body exceeds ${MAX_BODY_LENGTH} characters`);
	return trimmed;
}
function normalizeLimit(limit) {
	if (limit === void 0 || limit === null) return DEFAULT_PAGE_LIMIT;
	const n = Math.floor(limit);
	if (!Number.isFinite(n) || n < 1) throw CanopyError.invalidArgument("limit must be at least 1");
	return Math.min(n, MAX_PAGE_LIMIT);
}
function threadCollection(threadId) {
	return `thread:${validateId(threadId, "thread id")}`;
}
function messageKey(id, threadId) {
	const validId = validateId(id, "message id");
	if (threadId) return {
		collectionKey: threadCollection(threadId),
		rangeKey: validId
	};
	return {
		collectionKey: MESSAGES_COLLECTION,
		rangeKey: validId
	};
}
function agentStatusKey(threadId, agentId) {
	return {
		collectionKey: AGENT_STATUS_COLLECTION,
		rangeKey: `${validateId(threadId, "thread id")}:${agentId}`
	};
}
function toMessage(obj) {
	return {
		id: obj.value.id,
		thread_id: obj.value.thread_id ?? null,
		author_id: obj.value.author_id,
		author_kind: obj.value.author_kind ?? "human",
		body: obj.value.body,
		mention_ids: Array.isArray(obj.value.mention_ids) ? obj.value.mention_ids : [],
		reactions: obj.value.reactions ?? {},
		edited_at: obj.value.edited_at ?? null,
		reply_count: obj.value.reply_count ?? 0,
		last_reply_at: obj.value.last_reply_at ?? null,
		reply_author_ids: Array.isArray(obj.value.reply_author_ids) ? obj.value.reply_author_ids : [],
		subscribed_agent_ids: Array.isArray(obj.value.subscribed_agent_ids) ? obj.value.subscribed_agent_ids : [],
		revision: obj.revision,
		created_at: obj.createdAt,
		updated_at: obj.updatedAt
	};
}
function toAgentStatus(obj) {
	return {
		thread_id: obj.value.thread_id,
		agent_id: obj.value.agent_id,
		state: obj.value.state,
		summary: obj.value.summary,
		detail: obj.value.detail ?? null,
		updated_at: obj.value.updated_at ?? obj.updatedAt ?? obj.createdAt,
		revision: obj.revision
	};
}
function toTab(instance) {
	const title = typeof instance.metadata?.title === "string" && instance.metadata.title.length > 0 ? instance.metadata.title : instance.plugin.name;
	const icon = typeof instance.metadata?.icon === "string" && instance.metadata.icon.length > 0 ? instance.metadata.icon : void 0;
	return {
		name: title,
		...icon ? { icon } : {},
		plugin: {
			instance_id: instance.id,
			name: instance.plugin.name,
			version: instance.plugin.version
		},
		created_at: instance.createdAt
	};
}
let ChatService = class ChatService extends CanopyPlugin {
	async allowed_tab_plugins() {
		const allowed = Array.isArray(this.config?.tab_plugins) ? this.config.tab_plugins : [];
		return Promise.all(allowed.map(async (plugin) => {
			let manifest = null;
			try {
				manifest = await this.runtime.describePlugin(plugin.name, plugin.version);
			} catch {
				manifest = null;
			}
			return {
				name: plugin.name,
				version: plugin.version,
				...plugin.label ? { label: plugin.label } : {},
				...plugin.icon ? { icon: plugin.icon } : {},
				...plugin.config ? { config: plugin.config } : {},
				description: manifest?.description ?? null,
				config_schema: manifest?.config_schema ?? null
			};
		}));
	}
	async list_tabs() {
		return (await this.runtime.listChildren({ limit: 50 })).children.map(toTab);
	}
	async create_tab(name, plugin_name, plugin_version, template_label, user_config) {
		const trimmed = name.trim();
		if (trimmed.length === 0 || trimmed.length > 100) throw CanopyError.invalidArgument("invalid tab name");
		const allowed = Array.isArray(this.config?.tab_plugins) ? this.config.tab_plugins : [];
		const matched = allowed.find((plugin) => plugin.name === plugin_name && plugin.version === plugin_version && (template_label === void 0 || plugin.label === template_label)) ?? allowed.find((plugin) => plugin.name === plugin_name && plugin.version === plugin_version);
		if (!matched) throw CanopyError.permissionDenied("plugin is not allowed as a tab in this chat");
		const mergedConfig = {
			...user_config ?? {},
			...matched.config ?? {}
		};
		const tab = toTab(await this.runtime.createInstance({
			plugin: {
				name: plugin_name,
				version: plugin_version
			},
			config: mergedConfig,
			metadata: {
				title: trimmed,
				...matched.icon ? { icon: matched.icon } : {}
			}
		}));
		this.emitEvent("chat.tab_created", tab);
		return tab;
	}
	async delete_tab(instance_id) {
		if (!instance_id) throw CanopyError.invalidArgument("invalid tab id");
		const deleted = await this.runtime.deleteChildInstance(instance_id);
		if (!deleted) return null;
		const tab = toTab(deleted);
		this.emitEvent("chat.tab_deleted", tab);
		return tab;
	}
	async list_messages(limit, before) {
		const page = await this.runtime.queryObjects({
			collectionKey: MESSAGES_COLLECTION,
			limit: normalizeLimit(limit),
			direction: "desc",
			after: before ? { rangeKey: validateId(before, "cursor") } : void 0
		});
		return {
			messages: page.objects.map(toMessage).reverse(),
			next_cursor: page.next?.rangeKey ?? null
		};
	}
	async get_message(id, thread_id) {
		const stored = await this.runtime.getObject(messageKey(id, thread_id));
		return stored ? toMessage(stored) : null;
	}
	async send_message(body, mention_ids) {
		const trimmed = validateBody(body);
		const author = await this.runtime.getUser(this.userId);
		const authorKind = author?.kind ?? "human";
		const authorName = author?.displayName ?? this.userId;
		const rawMentionIds = Array.isArray(mention_ids) ? Array.from(new Set(mention_ids.filter((id) => typeof id === "string" && id.trim().length > 0))) : [];
		const mentionedUsers = rawMentionIds.length > 0 ? await this.runtime.getUsers(rawMentionIds) : [];
		const validMentionIds = mentionedUsers.map((user) => user.id);
		const mentionedAgents = mentionedUsers.filter((user) => user.kind === "agent" && user.status === "active" && user.id !== this.userId);
		const id = newSortableId();
		const message = toMessage(await this.runtime.putObject({
			key: messageKey(id),
			value: {
				id,
				thread_id: null,
				author_id: this.userId,
				author_kind: authorKind,
				body: trimmed,
				mention_ids: validMentionIds,
				reactions: {},
				edited_at: null,
				reply_count: 0,
				last_reply_at: null,
				reply_author_ids: [],
				subscribed_agent_ids: mentionedAgents.map((agent) => agent.id)
			}
		}));
		this.emitEvent("chat.message_created", message);
		for (const agent of mentionedAgents) await this.startThreadAgentSession(message.id, agent.id, agent.displayName, authorName, trimmed);
		return message;
	}
	async list_thread(thread_id, limit, before) {
		const page = await this.runtime.queryObjects({
			collectionKey: threadCollection(thread_id),
			limit: normalizeLimit(limit),
			direction: "desc",
			after: before ? { rangeKey: validateId(before, "cursor") } : void 0
		});
		return {
			messages: page.objects.map(toMessage).reverse(),
			next_cursor: page.next?.rangeKey ?? null
		};
	}
	async reply(thread_id, body, mention_ids) {
		const validThreadId = validateId(thread_id, "thread id");
		const trimmed = validateBody(body);
		const parent = await this.runtime.getObject(messageKey(validThreadId));
		if (parent === null) throw CanopyError.notFound("thread parent message not found");
		const author = await this.runtime.getUser(this.userId);
		const authorKind = author?.kind ?? "human";
		const authorName = author?.displayName ?? this.userId;
		const rawMentionIds = Array.isArray(mention_ids) ? Array.from(new Set(mention_ids.filter((id) => typeof id === "string" && id.trim().length > 0))) : [];
		const mentionedUsers = rawMentionIds.length > 0 ? await this.runtime.getUsers(rawMentionIds) : [];
		const validMentionIds = mentionedUsers.map((user) => user.id);
		const existingSubscribed = Array.isArray(parent.value.subscribed_agent_ids) ? parent.value.subscribed_agent_ids : [];
		const existingSubscribedSet = new Set(existingSubscribed);
		const newlyMentionedAgents = mentionedUsers.filter((user) => user.kind === "agent" && user.status === "active" && user.id !== this.userId && !existingSubscribedSet.has(user.id));
		const nextSubscribedAgentIds = newlyMentionedAgents.length > 0 ? [...existingSubscribed, ...newlyMentionedAgents.map((agent) => agent.id)] : existingSubscribed;
		const id = newSortableId();
		const replyMessage = toMessage(await this.runtime.putObject({
			key: messageKey(id, validThreadId),
			value: {
				id,
				thread_id: validThreadId,
				author_id: this.userId,
				author_kind: authorKind,
				body: trimmed,
				mention_ids: validMentionIds,
				reactions: {},
				edited_at: null,
				reply_count: 0,
				last_reply_at: null,
				reply_author_ids: [],
				subscribed_agent_ids: []
			}
		}));
		const nextReplyAuthors = parent.value.reply_author_ids.includes(this.userId) ? parent.value.reply_author_ids : [...parent.value.reply_author_ids, this.userId].slice(-6);
		const updatedParent = await this.runtime.putObject({
			key: messageKey(validThreadId),
			value: {
				...parent.value,
				reply_count: (parent.value.reply_count ?? 0) + 1,
				last_reply_at: replyMessage.created_at,
				reply_author_ids: nextReplyAuthors,
				subscribed_agent_ids: nextSubscribedAgentIds
			}
		});
		this.emitEvent("chat.message_updated", toMessage(updatedParent));
		this.emitEvent("chat.reply_created", replyMessage);
		for (const agentId of existingSubscribed) {
			if (agentId === this.userId) continue;
			this.emitEvent("chat.thread_agent_prompt", {
				thread_id: validThreadId,
				agent_id: agentId,
				reply_id: replyMessage.id,
				author_id: this.userId,
				author_name: authorName,
				author_kind: authorKind,
				body: trimmed
			});
		}
		for (const agent of newlyMentionedAgents) await this.startThreadAgentSession(validThreadId, agent.id, agent.displayName, authorName, trimmed, parent.value.body);
		if (authorKind === "agent") await this.writeAgentStatus(validThreadId, this.userId, "done", "", null);
		return replyMessage;
	}
	async edit_message(id, body, thread_id) {
		const trimmed = validateBody(body);
		const key = messageKey(id, thread_id);
		const existing = await this.runtime.getObject(key);
		if (existing === null) throw CanopyError.notFound("message not found");
		if (existing.value.author_id !== this.userId) throw CanopyError.permissionDenied("only the author can edit this message");
		const message = toMessage(await this.runtime.putObject({
			key,
			value: {
				...existing.value,
				body: trimmed,
				edited_at: (/* @__PURE__ */ new Date()).toISOString()
			}
		}));
		this.emitEvent(thread_id ? "chat.reply_updated" : "chat.message_updated", message);
		return message;
	}
	async delete_message(id, thread_id) {
		const key = messageKey(id, thread_id);
		const existing = await this.runtime.getObject(key);
		if (existing === null) return null;
		if (existing.value.author_id !== this.userId) throw CanopyError.permissionDenied("only the author can delete this message");
		const deleted = await this.runtime.deleteObject(key);
		if (deleted === null) return null;
		const message = toMessage(deleted);
		if (thread_id) {
			const parent = await this.runtime.getObject(messageKey(thread_id));
			if (parent !== null) {
				const updatedParent = await this.runtime.putObject({
					key: messageKey(thread_id),
					value: {
						...parent.value,
						reply_count: Math.max(0, (parent.value.reply_count ?? 0) - 1)
					}
				});
				this.emitEvent("chat.message_updated", toMessage(updatedParent));
			}
			this.emitEvent("chat.reply_deleted", message);
		} else this.emitEvent("chat.message_deleted", message);
		return message;
	}
	async toggle_reaction(id, emoji, thread_id) {
		const trimmedEmoji = typeof emoji === "string" ? emoji.trim() : "";
		if (trimmedEmoji.length === 0 || trimmedEmoji.length > MAX_EMOJI_LENGTH) throw CanopyError.invalidArgument("invalid reaction emoji");
		const key = messageKey(id, thread_id);
		const existing = await this.runtime.getObject(key);
		if (existing === null) throw CanopyError.notFound("message not found");
		const nextReactions = { ...existing.value.reactions ?? {} };
		const currentUsers = Array.isArray(nextReactions[trimmedEmoji]) ? [...nextReactions[trimmedEmoji]] : [];
		const existingIdx = currentUsers.indexOf(this.userId);
		if (existingIdx >= 0) {
			currentUsers.splice(existingIdx, 1);
			if (currentUsers.length === 0) delete nextReactions[trimmedEmoji];
			else nextReactions[trimmedEmoji] = currentUsers;
		} else {
			currentUsers.push(this.userId);
			nextReactions[trimmedEmoji] = currentUsers;
		}
		const message = toMessage(await this.runtime.putObject({
			key,
			value: {
				...existing.value,
				reactions: nextReactions
			}
		}));
		this.emitEvent(thread_id ? "chat.reply_updated" : "chat.message_updated", message);
		return message;
	}
	async update_agent_status(thread_id, summary, state, detail) {
		const validThreadId = validateId(thread_id, "thread id");
		const nextState = state ?? "working";
		if (!VALID_STATUS_STATES.has(nextState)) throw CanopyError.invalidArgument("invalid agent status state");
		const trimmedSummary = typeof summary === "string" ? summary.trim() : "";
		if (trimmedSummary.length > MAX_STATUS_SUMMARY_LENGTH) throw CanopyError.invalidArgument(`status summary exceeds ${MAX_STATUS_SUMMARY_LENGTH} characters`);
		const trimmedDetail = typeof detail === "string" && detail.trim().length > 0 ? detail.trim() : null;
		if (trimmedDetail !== null && trimmedDetail.length > MAX_STATUS_DETAIL_LENGTH) throw CanopyError.invalidArgument(`status detail exceeds ${MAX_STATUS_DETAIL_LENGTH} characters`);
		return this.writeAgentStatus(validThreadId, this.userId, nextState, trimmedSummary, trimmedDetail);
	}
	async list_agent_statuses(thread_id) {
		const range = thread_id ? {
			start: `${validateId(thread_id, "thread id")}:`,
			end: `${validateId(thread_id, "thread id")}:\uffff`
		} : void 0;
		return (await this.runtime.queryObjects({
			collectionKey: AGENT_STATUS_COLLECTION,
			range,
			limit: MAX_PAGE_LIMIT,
			direction: "asc"
		})).objects.map(toAgentStatus);
	}
	async startThreadAgentSession(threadId, agentId, agentDisplayName, authorName, messageBody, parentBody) {
		const lines = [`You (${agentDisplayName}) were mentioned in Canopy chat plugin instance ${this.instanceId} by ${authorName}.`, `- Thread ID: ${threadId}`];
		if (parentBody !== void 0) lines.push(`- Thread topic:`, parentBody, `- Mentioned in reply:`, messageBody);
		else lines.push(`- Message:`, messageBody);
		lines.push(``, `Use your Canopy MCP tools on plugin instance ${this.instanceId}:`, `- Call \`update_agent_status\` with thread_id="${threadId}" as soon as you pick up a request and as you make progress (each call overwrites the previous status).`, `- Call \`list_thread\` with thread_id="${threadId}" if you need full thread context.`, `- Call \`reply\` with thread_id="${threadId}" to post your Markdown response in this thread (this automatically clears your status).`, ``, `Note: You will be prompted on subsequent replies in this thread. If you are engaged in a back-and-forth with another agent, determine when the conversation has reached a conclusion or no further action is needed and stop responding to avoid loops.`);
		await this.runtime.createAgentSession({
			agentId,
			prompt: lines.join("\n"),
			context: {
				plugin_instance_id: this.instanceId,
				thread_id: threadId,
				parent_message_id: threadId
			},
			subscriptions: [{
				eventName: "chat.thread_agent_prompt",
				filter: {
					thread_id: threadId,
					agent_id: agentId
				}
			}]
		});
	}
	async writeAgentStatus(threadId, agentId, state, summary, detail) {
		const status = toAgentStatus(await this.runtime.putObject({
			key: agentStatusKey(threadId, agentId),
			value: {
				thread_id: threadId,
				agent_id: agentId,
				state,
				summary,
				detail,
				updated_at: (/* @__PURE__ */ new Date()).toISOString()
			}
		}));
		this.emitEvent("chat.agent_status_updated", status);
		return status;
	}
};
__decorate([
	rpc("List plugin types allowed as tabs inside this chat channel with their config schemas"),
	__decorateMetadata("design:type", Function),
	__decorateMetadata("design:paramtypes", []),
	__decorateMetadata("design:returntype", Promise)
], ChatService.prototype, "allowed_tab_plugins", null);
__decorate([
	rpc("List child plugin tabs mounted in this chat channel"),
	__decorateMetadata("design:type", Function),
	__decorateMetadata("design:paramtypes", []),
	__decorateMetadata("design:returntype", Promise)
], ChatService.prototype, "list_tabs", null);
__decorate([
	rpc("Add a new child plugin tab to this chat channel"),
	__decorateParam(0, param("Display title for the tab")),
	__decorateParam(1, param("Plugin name")),
	__decorateParam(2, param("Plugin version")),
	__decorateParam(3, param("Optional template label when multiple templates share a plugin identity", { optional: true })),
	__decorateParam(4, param("Optional user-supplied configuration fields for the child tab plugin", { optional: true })),
	__decorateMetadata("design:type", Function),
	__decorateMetadata("design:paramtypes", [
		String,
		String,
		String,
		String,
		typeof Record === "undefined" ? Object : Record
	]),
	__decorateMetadata("design:returntype", Promise)
], ChatService.prototype, "create_tab", null);
__decorate([
	rpc("Remove a child plugin tab from this chat channel"),
	__decorateParam(0, param("Child plugin instance ID")),
	__decorateMetadata("design:type", Function),
	__decorateMetadata("design:paramtypes", [String]),
	__decorateMetadata("design:returntype", Promise)
], ChatService.prototype, "delete_tab", null);
__decorate([
	rpc("List top-level messages in chronological order, with cursor pagination for older history"),
	__decorateParam(0, param("Maximum number of messages to return (1-100)", {
		optional: true,
		integer: true,
		minimum: 1,
		maximum: MAX_PAGE_LIMIT
	})),
	__decorateParam(1, param("Cursor returned as next_cursor from a previous page to load older messages", { optional: true })),
	__decorateMetadata("design:type", Function),
	__decorateMetadata("design:paramtypes", [Number, String]),
	__decorateMetadata("design:returntype", Promise)
], ChatService.prototype, "list_messages", null);
__decorate([
	rpc("Get a single message or thread reply by ID"),
	__decorateParam(0, param("Message ID")),
	__decorateParam(1, param("Parent thread ID if fetching a reply", { optional: true })),
	__decorateMetadata("design:type", Function),
	__decorateMetadata("design:paramtypes", [String, String]),
	__decorateMetadata("design:returntype", Promise)
], ChatService.prototype, "get_message", null);
__decorate([
	rpc("Post a new top-level message; @mentioning an agent starts a thread and subscribes the agent to human replies"),
	__decorateParam(0, param("Markdown message body")),
	__decorateParam(1, param("Optional list of mentioned user IDs", {
		optional: true,
		items: String
	})),
	__decorateMetadata("design:type", Function),
	__decorateMetadata("design:paramtypes", [String, Array]),
	__decorateMetadata("design:returntype", Promise)
], ChatService.prototype, "send_message", null);
__decorate([
	rpc("List replies in a thread in chronological order, with cursor pagination for older replies"),
	__decorateParam(0, param("Parent message / thread ID")),
	__decorateParam(1, param("Maximum number of replies to return (1-100)", {
		optional: true,
		integer: true,
		minimum: 1,
		maximum: MAX_PAGE_LIMIT
	})),
	__decorateParam(2, param("Cursor returned as next_cursor from a previous page to load older replies", { optional: true })),
	__decorateMetadata("design:type", Function),
	__decorateMetadata("design:paramtypes", [
		String,
		Number,
		String
	]),
	__decorateMetadata("design:returntype", Promise)
], ChatService.prototype, "list_thread", null);
__decorate([
	rpc("Post a reply in an existing thread; @mentioning a new agent subscribes it to this thread without creating a nested thread"),
	__decorateParam(0, param("Parent message / thread ID")),
	__decorateParam(1, param("Markdown reply body")),
	__decorateParam(2, param("Optional list of mentioned user IDs", {
		optional: true,
		items: String
	})),
	__decorateMetadata("design:type", Function),
	__decorateMetadata("design:paramtypes", [
		String,
		String,
		Array
	]),
	__decorateMetadata("design:returntype", Promise)
], ChatService.prototype, "reply", null);
__decorate([
	rpc("Edit an existing message or thread reply (author only)"),
	__decorateParam(0, param("Message ID")),
	__decorateParam(1, param("Updated Markdown message body")),
	__decorateParam(2, param("Parent thread ID if editing a reply", { optional: true })),
	__decorateMetadata("design:type", Function),
	__decorateMetadata("design:paramtypes", [
		String,
		String,
		String
	]),
	__decorateMetadata("design:returntype", Promise)
], ChatService.prototype, "edit_message", null);
__decorate([
	rpc("Delete an existing message or thread reply (author only)"),
	__decorateParam(0, param("Message ID")),
	__decorateParam(1, param("Parent thread ID if deleting a reply", { optional: true })),
	__decorateMetadata("design:type", Function),
	__decorateMetadata("design:paramtypes", [String, String]),
	__decorateMetadata("design:returntype", Promise)
], ChatService.prototype, "delete_message", null);
__decorate([
	rpc("Add or remove an emoji reaction on a message or thread reply"),
	__decorateParam(0, param("Message ID")),
	__decorateParam(1, param("Emoji string (e.g. 👍)")),
	__decorateParam(2, param("Parent thread ID if reacting to a reply", { optional: true })),
	__decorateMetadata("design:type", Function),
	__decorateMetadata("design:paramtypes", [
		String,
		String,
		String
	]),
	__decorateMetadata("design:returntype", Promise)
], ChatService.prototype, "toggle_reaction", null);
__decorate([
	rpc("Overwrite the caller's live progress status on a thread (intended for agents)"),
	__decorateParam(0, param("Thread ID")),
	__decorateParam(1, param("Short status summary (empty string to clear)")),
	__decorateParam(2, param("Status state", {
		optional: true,
		enum: [
			"thinking",
			"working",
			"done",
			"error"
		]
	})),
	__decorateParam(3, param("Optional longer progress detail", { optional: true })),
	__decorateMetadata("design:type", Function),
	__decorateMetadata("design:paramtypes", [
		String,
		String,
		Object,
		String
	]),
	__decorateMetadata("design:returntype", Promise)
], ChatService.prototype, "update_agent_status", null);
__decorate([
	rpc("List live agent progress statuses, optionally scoped to a single thread"),
	__decorateParam(0, param("Optional thread ID filter", { optional: true })),
	__decorateMetadata("design:type", Function),
	__decorateMetadata("design:paramtypes", [String]),
	__decorateMetadata("design:returntype", Promise)
], ChatService.prototype, "list_agent_statuses", null);
ChatService = __decorate([service("Channel chat plugin with Markdown, threads, reactions, @mention agent sessions, and child tabs", {
	config: ChatConfig,
	events: ChatEvents
})], ChatService);
var service_default = ChatService;

//#endregion
export { AllowedTabPlugin, ChatConfig, ChatEvents, service_default as default };