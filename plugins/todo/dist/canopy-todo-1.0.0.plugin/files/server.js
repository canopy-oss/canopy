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
var TodoEvents = class {
	"todo.created";
	"todo.updated";
	"todo.deleted";
};
__decorate([event("Emitted when a new task is created"), __decorateMetadata("design:type", Object)], TodoEvents.prototype, "todo.created", void 0);
__decorate([event("Emitted when a task is completed or reopened"), __decorateMetadata("design:type", Object)], TodoEvents.prototype, "todo.updated", void 0);
__decorate([event("Emitted when a task is deleted"), __decorateMetadata("design:type", Object)], TodoEvents.prototype, "todo.deleted", void 0);
const COLLECTION = "tasks";
const MAX_TASKS = 100;
function taskKey(id) {
	if (id.length === 0 || id.length > 64 || !/^[a-zA-Z0-9-]+$/.test(id)) throw CanopyError.invalidArgument("invalid task id");
	return {
		collectionKey: COLLECTION,
		rangeKey: id
	};
}
function toTodo(obj) {
	return {
		id: obj.value.id,
		title: obj.value.title,
		description: obj.value.description ?? null,
		completed: obj.value.completed,
		created_by: obj.value.created_by ?? "",
		assignee_id: obj.value.assignee_id ?? null,
		revision: obj.revision,
		created_at: obj.createdAt,
		updated_at: obj.updatedAt
	};
}
let TodoService = class TodoService extends CanopyPlugin {
	async create(title, description) {
		const trimmed = title.trim();
		if (trimmed.length === 0 || trimmed.length > 200) throw CanopyError.invalidArgument("invalid task title");
		const trimmedDesc = typeof description === "string" ? description.trim() : "";
		if (trimmedDesc.length > 4e3) throw CanopyError.invalidArgument("task description is too long");
		const id = crypto.randomUUID();
		const key = taskKey(id);
		const todo = toTodo(await this.runtime.putObject({
			key,
			value: {
				id,
				title: trimmed,
				description: trimmedDesc.length > 0 ? trimmedDesc : null,
				completed: false,
				created_by: this.userId,
				assignee_id: null
			}
		}));
		this.emitEvent("todo.created", todo);
		return todo;
	}
	async get(id) {
		const stored = await this.runtime.getObject(taskKey(id));
		return stored ? toTodo(stored) : null;
	}
	async list() {
		return (await this.runtime.queryObjects({
			collectionKey: COLLECTION,
			limit: MAX_TASKS,
			direction: "asc"
		})).objects.map(toTodo);
	}
	async complete(id, completed) {
		const key = taskKey(id);
		const existing = await this.runtime.getObject(key);
		if (existing === null) throw CanopyError.notFound("task not found");
		const todo = toTodo(await this.runtime.putObject({
			key,
			value: {
				...existing.value,
				completed
			}
		}));
		this.emitEvent("todo.updated", todo);
		return todo;
	}
	async assign(id, assignee_id) {
		const key = taskKey(id);
		const existing = await this.runtime.getObject(key);
		if (existing === null) throw CanopyError.notFound("task not found");
		const trimmed = assignee_id.trim();
		let nextAssignee = null;
		let assignedAgent = null;
		if (trimmed.length > 0) {
			const user = await this.runtime.getUser(trimmed);
			if (user === null) throw CanopyError.notFound("assignee user not found");
			nextAssignee = user.id;
			if (user.kind === "agent") assignedAgent = {
				id: user.id,
				displayName: user.displayName
			};
		}
		const todo = toTodo(await this.runtime.putObject({
			key,
			value: {
				...existing.value,
				assignee_id: nextAssignee
			}
		}));
		this.emitEvent("todo.updated", todo);
		if (assignedAgent !== null) await this.runtime.createAgentSession({
			agentId: assignedAgent.id,
			prompt: [
				`You (${assignedAgent.displayName}) were assigned a todo in plugin instance ${this.instanceId}:`,
				`- Todo ID: ${todo.id}`,
				`- Title: ${todo.title}`,
				...todo.description ? [`- Description: ${todo.description}`] : [],
				``,
				`Use your Canopy MCP tools on plugin instance ${this.instanceId} (e.g. list_assignees, create, assign, complete) to fulfill this todo.`
			].join("\n"),
			context: {
				plugin_instance_id: this.instanceId,
				todo_id: todo.id,
				todo_title: todo.title
			},
			subscriptions: [{
				eventName: "todo.updated",
				filter: { assignee_id: assignedAgent.id }
			}]
		});
		return todo;
	}
	async list_assignees(query) {
		return this.runtime.listUsers(query ? { query } : {});
	}
	async delete(id) {
		const deleted = await this.runtime.deleteObject(taskKey(id));
		if (!deleted) return null;
		const todo = toTodo(deleted);
		this.emitEvent("todo.deleted", todo);
		return todo;
	}
	async trigger_agent(agent_id, prompt) {
		if (!agent_id.trim()) throw CanopyError.invalidArgument("Invalid agent ID");
		return this.runtime.createAgentSession({
			agentId: agent_id,
			prompt,
			context: { plugin_instance_id: this.instanceId },
			subscriptions: [{ eventName: "todo.updated" }]
		});
	}
};
__decorate([
	rpc("Create a new task"),
	__decorateParam(0, param("Task title")),
	__decorateParam(1, param("Optional detailed description", { optional: true })),
	__decorateMetadata("design:type", Function),
	__decorateMetadata("design:paramtypes", [String, String]),
	__decorateMetadata("design:returntype", Promise)
], TodoService.prototype, "create", null);
__decorate([
	rpc("Get a task by ID"),
	__decorateParam(0, param("Task ID")),
	__decorateMetadata("design:type", Function),
	__decorateMetadata("design:paramtypes", [String]),
	__decorateMetadata("design:returntype", Promise)
], TodoService.prototype, "get", null);
__decorate([
	rpc("List tasks"),
	__decorateMetadata("design:type", Function),
	__decorateMetadata("design:paramtypes", []),
	__decorateMetadata("design:returntype", Promise)
], TodoService.prototype, "list", null);
__decorate([
	rpc("Mark a task completed or open"),
	__decorateParam(0, param("Task ID")),
	__decorateParam(1, param("Whether the task is completed")),
	__decorateMetadata("design:type", Function),
	__decorateMetadata("design:paramtypes", [String, Boolean]),
	__decorateMetadata("design:returntype", Promise)
], TodoService.prototype, "complete", null);
__decorate([
	rpc("Assign or unassign a task"),
	__decorateParam(0, param("Task ID")),
	__decorateParam(1, param("Assignee user ID, or empty string to unassign")),
	__decorateMetadata("design:type", Function),
	__decorateMetadata("design:paramtypes", [String, String]),
	__decorateMetadata("design:returntype", Promise)
], TodoService.prototype, "assign", null);
__decorate([
	rpc("List users eligible for assignment in this todo instance"),
	__decorateParam(0, param("Optional search query", { optional: true })),
	__decorateMetadata("design:type", Function),
	__decorateMetadata("design:paramtypes", [String]),
	__decorateMetadata("design:returntype", Promise)
], TodoService.prototype, "list_assignees", null);
__decorate([
	rpc("Delete a task by ID"),
	__decorateParam(0, param("Task ID")),
	__decorateMetadata("design:type", Function),
	__decorateMetadata("design:paramtypes", [String]),
	__decorateMetadata("design:returntype", Promise)
], TodoService.prototype, "delete", null);
__decorate([
	rpc("Start an agent session for this todo list"),
	__decorateParam(0, param("Agent user ID")),
	__decorateParam(1, param("Prompt for the agent")),
	__decorateMetadata("design:type", Function),
	__decorateMetadata("design:paramtypes", [String, String]),
	__decorateMetadata("design:returntype", Promise)
], TodoService.prototype, "trigger_agent", null);
TodoService = __decorate([service("Task list plugin backed by Canopy tenant object storage", { events: TodoEvents })], TodoService);
var service_default = TodoService;

//#endregion
export { TodoEvents, service_default as default };