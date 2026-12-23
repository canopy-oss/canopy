import * as rt from "nsh:rt";
import { append, bindProp, clone, component, element, insert, prop, setup, template } from "nsh:rt";
import { cleanup, context, effect, horizontalSizeClass, host, mount, nativeComponent, platform, resource, setColorScheme, setTheme, signal, untracked } from "nsh";
import { NavPage, NavStack, SplitView, createNavStack } from "nsh/base";
import { Alert, AlertDescription, Avatar, Badge, Button, Dialog, DialogClose, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle, Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle, Field, FieldDescription, FieldGroup, FieldLabel, Icon, Input, InputGroup, InputGroupAddon, ScrollArea, Select, Skeleton, Spinner, Switch } from "nsh-longbridge";

//#region \0nsh-app
(0, rt.target)?.("0.10.0");
setup(null, null, null, null, "{\"id\":null,\"name\":null,\"version\":null,\"build\":null,\"development\":false}");

//#endregion
//#region ../../../canopy-plugin/ts/generated.ts
const HOST_CHANNELS = {
	rpc: "canopy.rpc",
	mountSurface: "canopy.mountSurface",
	unmountSurface: "canopy.unmountSurface",
	getUsers: "canopy.users.get",
	listUsers: "canopy.users.list",
	setRailHidden: "canopy.setRailHidden",
	theme: "canopy.theme",
	event: "canopy.event",
	linkState: "canopy.linkState"
};
const PLUGIN_SURFACE_COMPONENT = "canopy.plugin-surface";

//#endregion
//#region ../../../canopy-plugin/ts/provider.tsx
const CanopyContext = context(null);
function applyHostTheme(theme) {
	if (!theme || typeof theme !== "object") return;
	const candidate = theme;
	if (!candidate.cssVars) return;
	setTheme(candidate);
	if (candidate.appearance === "light" || candidate.appearance === "dark" || candidate.appearance === "system") setColorScheme(candidate.appearance);
}
function initialLinkState(params) {
	return params.linkState === "connected" ? "connected" : "disconnected";
}
function createRpcProxy(call) {
	return new Proxy({}, { get(_target, prop) {
		if (typeof prop !== "string" || prop === "then") return;
		return (...args) => call(prop, args);
	} });
}
/** Provides Canopy host RPC, link state, theme synchronization, user directory, and live events to child components. */
function CanopyProvider(props) {
	const params = host.params ?? {};
	const linkState = signal(initialLinkState(params));
	const theme = signal(params.theme ?? null);
	const currentUser = signal(params.currentUser ?? null);
	const rawTenant = params.tenant;
	const tenant = signal(rawTenant && typeof rawTenant === "object" && typeof rawTenant.slug === "string" && typeof rawTenant.name === "string" ? {
		slug: rawTenant.slug,
		name: rawTenant.name
	} : null);
	const listeners = /* @__PURE__ */ new Set();
	const getUsers = async (ids) => {
		const unique = Array.from(new Set(ids.filter((id) => id.length > 0)));
		if (unique.length === 0) return {};
		const response = await host.call(HOST_CHANNELS.getUsers, { ids: unique });
		const map = {};
		if (response?.users) for (const user of response.users) map[user.id] = user;
		return map;
	};
	const listUsers = async (query) => {
		return await host.call(HOST_CHANNELS.listUsers, query ?? {});
	};
	const setRailHidden = async (hidden) => {
		try {
			await host.call(HOST_CHANNELS.setRailHidden, { hidden });
		} catch {}
	};
	if (params.theme) applyHostTheme(params.theme);
	const unsubTheme = host.on(HOST_CHANNELS.theme, (incoming) => {
		if (incoming && typeof incoming === "object") {
			theme.set(incoming);
			applyHostTheme(incoming);
		}
	});
	const unsubLink = host.on(HOST_CHANNELS.linkState, (incoming) => {
		const parsed = incoming;
		if (parsed?.state === "connected" || parsed?.state === "disconnected") linkState.set(parsed.state);
	});
	const unsubEvents = host.on(HOST_CHANNELS.event, (incoming) => {
		const event = incoming ?? {
			name: "",
			payload: null
		};
		for (const listener of listeners) listener(event);
	});
	cleanup(() => {
		unsubTheme();
		unsubLink();
		unsubEvents();
		listeners.clear();
	});
	const value = {
		linkState,
		theme,
		currentUser,
		tenant,
		call: (fn, args) => host.call(HOST_CHANNELS.rpc, {
			function: fn,
			data: args
		}),
		subscribe: (handler) => {
			listeners.add(handler);
			return () => {
				listeners.delete(handler);
			};
		},
		getUsers,
		listUsers,
		setRailHidden
	};
	return component(CanopyContext.Provider, {
		value,
		get children() {
			return props.children;
		}
	});
}
/** Returns typed RPC, link state, theme, user directory, and auto-cleaned event helpers from `<CanopyProvider>`. */
function useCanopy() {
	const ctx = CanopyContext();
	if (!ctx) throw new Error("useCanopy() must be called inside <CanopyProvider>");
	const rpc = createRpcProxy(ctx.call);
	const onEvent = (handler) => {
		const unsubscribe = typeof handler === "function" ? ctx.subscribe((event) => handler(event)) : ctx.subscribe((event) => {
			const fn = handler[event.name];
			fn?.(event.payload);
		});
		cleanup(unsubscribe);
		return unsubscribe;
	};
	const useUser = (idOrAccessor) => {
		const resolved = signal(null);
		effect(() => {
			const id = typeof idOrAccessor === "function" ? idOrAccessor() : idOrAccessor;
			if (!id) {
				resolved.set(null);
				return;
			}
			let active = true;
			cleanup(() => {
				active = false;
			});
			ctx.getUsers([id]).then((users) => {
				if (active) resolved.set(users[id] ?? null);
			}).catch(() => {});
		});
		return resolved;
	};
	const useUsers = (idsOrAccessor) => {
		const resolved = signal({});
		effect(() => {
			const ids = typeof idsOrAccessor === "function" ? idsOrAccessor() : idsOrAccessor;
			if (ids.length === 0) {
				resolved.set({});
				return;
			}
			let active = true;
			cleanup(() => {
				active = false;
			});
			ctx.getUsers(ids).then((users) => {
				if (active) resolved.set(users);
			}).catch(() => {});
		});
		return resolved;
	};
	return {
		rpc,
		linkState: ctx.linkState,
		theme: ctx.theme,
		currentUser: ctx.currentUser,
		tenant: ctx.tenant,
		onEvent,
		getUsers: ctx.getUsers,
		listUsers: ctx.listUsers,
		useUser,
		useUsers,
		setRailHidden: ctx.setRailHidden
	};
}

//#endregion
//#region ../../../canopy-plugin/ts/surface.tsx
const NativePluginSurface = nativeComponent(PLUGIN_SURFACE_COMPONENT, { props: ["surfaceId"] });
/** Embeds another Canopy plugin instance anywhere inside an NSH layout tree. */
function PluginSurface(props) {
	const surfaceId = signal(null);
	const error = signal(null);
	effect(() => {
		const req = {
			instanceId: props.instanceId,
			name: props.name,
			version: props.version
		};
		let cancelled = false;
		let mountedId = null;
		surfaceId.set(null);
		error.set(null);
		host.call(HOST_CHANNELS.mountSurface, req).then((res) => {
			if (cancelled) {
				if (res?.surfaceId) host.call(HOST_CHANNELS.unmountSurface, { surfaceId: res.surfaceId }).catch(() => {});
				return;
			}
			mountedId = res.surfaceId;
			surfaceId.set(res.surfaceId);
		}).catch((err) => {
			if (!cancelled) error.set(err instanceof Error ? err.message : String(err));
		});
		return () => {
			cancelled = true;
			if (mountedId) {
				const id = mountedId;
				mountedId = null;
				host.call(HOST_CHANNELS.unmountSurface, { surfaceId: id }).catch(() => {});
			}
		};
	});
	return (() => {
		const __nsh_hv0 = element("view");
		bindProp(__nsh_hv0, "class", () => props.class ?? "flex-1");
		bindProp(__nsh_hv0, "style", () => props.style);
		insert(__nsh_hv0, [() => error() !== null && (() => {
			const __nsh_hv1 = element("view");
			prop(__nsh_hv1, "class", "flex-1 items-center justify-center p-4");
			const __nsh_hv2 = element("text");
			prop(__nsh_hv2, "class", "text-xs text-destructive");
			insert(__nsh_hv2, () => error());
			append(__nsh_hv1, __nsh_hv2);
			return __nsh_hv1;
		})(), () => surfaceId() !== null && component(NativePluginSurface, {
			get surfaceId() {
				return surfaceId();
			},
			class: "flex-1"
		})]);
		return __nsh_hv0;
	})();
}

//#endregion
//#region components/CreateSpaceDialog.tsx
const __nsh_ht0$1 = template([
	"text",
	{ class: "text-sm font-medium text-foreground" },
	"Name"
]);
const __nsh_ht1 = template([
	"text",
	{ class: "text-sm font-medium text-foreground" },
	"Plugin type"
]);
const __nsh_ht2 = template([
	"text",
	{ class: "text-sm font-medium text-foreground" },
	"Folder"
]);
const __nsh_ht3 = template([
	"text",
	{ class: "text-sm font-medium text-foreground" },
	"Access control"
]);
const __nsh_ht4 = template([
	"text",
	{ class: "text-xs text-muted-foreground" },
	"Loading members..."
]);
const __nsh_ht5 = template([
	"text",
	{ class: "text-xs text-muted-foreground px-2.5 py-2" },
	"No matching users"
]);
const NO_FOLDER_VALUE = "__none__";
function humanizeKey(key) {
	return key.replace(/[_-]+/g, " ").replace(/\b\w/g, (ch) => ch.toUpperCase());
}
function editableFieldsForPlugin(plugin) {
	const schema = plugin?.config_schema;
	if (!schema || schema.type !== "object" || !schema.properties) return [];
	const locked = plugin?.config ?? {};
	const requiredSet = new Set(schema.required ?? []);
	const fields = [];
	for (const [key, propSchema] of Object.entries(schema.properties)) {
		if (key in locked) continue;
		if (propSchema.type !== "string" && propSchema.type !== "number" && propSchema.type !== "integer" && propSchema.type !== "boolean") continue;
		fields.push({
			key,
			label: humanizeKey(key),
			schema: propSchema,
			required: requiredSet.has(key)
		});
	}
	return fields;
}
function CreateSpaceDialog(props) {
	const step = signal(1);
	const name = signal("");
	const selectedPluginKey = signal("0");
	const folderId = signal(null);
	const configValues = signal({});
	const accessMode = signal("public");
	const memberQuery = signal("");
	const selectedMembers = signal({});
	effect(() => {
		if (props.open()) {
			step.set(1);
			name.set("");
			selectedPluginKey.set("0");
			folderId.set(props.initialFolderId());
			configValues.set({});
			accessMode.set("public");
			memberQuery.set("");
			selectedMembers.set({});
		}
	});
	const selectedPlugin = () => {
		const plugins = props.allowed();
		if (plugins.length === 0) return null;
		const idx = Number.parseInt(selectedPluginKey(), 10);
		return plugins[Number.isFinite(idx) && idx >= 0 && idx < plugins.length ? idx : 0] ?? null;
	};
	const fields = () => editableFieldsForPlugin(selectedPlugin());
	const hasConfigStep = () => fields().length > 0;
	const userDirectory = resource(() => props.open() && step() === 1 && accessMode() === "membership" ? memberQuery().trim() : null, async (query) => {
		return (await props.listUsers(query ? {
			query,
			limit: 12
		} : { limit: 12 })).users;
	}, { initialValue: [] });
	const setFieldValue = (key, value) => {
		configValues.set({
			...configValues(),
			[key]: value
		});
	};
	const toggleMember = (user) => {
		const current = { ...selectedMembers() };
		if (current[user.id]) delete current[user.id];
		else current[user.id] = user;
		selectedMembers.set(current);
	};
	const buildUserConfig = () => {
		const out = {};
		const values = configValues();
		for (const f of fields()) {
			const raw = values[f.key];
			if (f.schema.type === "boolean") {
				if (typeof raw === "boolean") out[f.key] = raw;
				else if (f.required) out[f.key] = false;
				continue;
			}
			if (f.schema.type === "number" || f.schema.type === "integer") {
				const str = typeof raw === "string" ? raw.trim() : "";
				if (str.length === 0) {
					if (f.required) return {
						valid: false,
						config: {}
					};
					continue;
				}
				const parsed = f.schema.type === "integer" ? Number.parseInt(str, 10) : Number(str);
				if (!Number.isFinite(parsed)) return {
					valid: false,
					config: {}
				};
				out[f.key] = parsed;
				continue;
			}
			const str = typeof raw === "string" ? raw.trim() : "";
			if (str.length === 0) {
				if (f.required) return {
					valid: false,
					config: {}
				};
				continue;
			}
			out[f.key] = str;
		}
		return {
			valid: true,
			config: out
		};
	};
	const step1Valid = () => Boolean(name().trim()) && selectedPlugin() !== null && !props.busy() && !props.disabled();
	const canSubmit = () => step1Valid() && buildUserConfig().valid;
	const submit = async () => {
		const plugin = selectedPlugin();
		const mode = accessMode();
		const { valid, config } = buildUserConfig();
		if (!plugin || !mode || !valid || !name().trim() || props.busy() || props.disabled()) return;
		const access = mode === "public" ? { type: "public" } : {
			type: "membership",
			users: Object.keys(selectedMembers())
		};
		await props.onCreate({
			name: name().trim(),
			plugin,
			folderId: folderId(),
			userConfig: config,
			access
		});
	};
	const handlePrimaryAction = () => {
		if (step() === 1 && hasConfigStep()) {
			if (step1Valid()) step.set(2);
			return;
		}
		submit();
	};
	const pluginItems = () => props.allowed().map((plugin, idx) => ({
		value: String(idx),
		title: plugin.label ? `${plugin.label} (${plugin.name})` : `${plugin.name} v${plugin.version}`
	}));
	const folderItems = () => [{
		value: NO_FOLDER_VALUE,
		title: "Root"
	}, ...props.folders().map((f) => ({
		value: f.id,
		title: f.name
	}))];
	const accessItems = () => [{
		value: "public",
		title: `Everyone in ${props.tenantName()} can access`
	}, {
		value: "membership",
		title: `Specific people in ${props.tenantName()} can access`
	}];
	const memberList = () => (userDirectory() ?? []).filter((u) => !props.currentUserId() || u.id !== props.currentUserId());
	const chosenMembers = () => Object.values(selectedMembers());
	return component(Dialog, {
		get open() {
			return props.open();
		},
		onOpenChange: ({ open }) => props.onOpenChange(open),
		get children() {
			return component(DialogContent, {
				class: "max-w-lg w-full p-0 gap-0 overflow-hidden",
				get children() {
					return [
						component(DialogHeader, {
							class: "px-6 pt-5 pb-4 border-b border-border bg-card/40",
							get children() {
								return [(() => {
									const __nsh_hv0 = element("view");
									prop(__nsh_hv0, "class", "flex-row items-center justify-between gap-2");
									insert(__nsh_hv0, [component(DialogTitle, { get children() {
										return step() === 1 ? "New space" : `Configure ${selectedPlugin()?.label ?? selectedPlugin()?.name ?? "space"}`;
									} }), () => hasConfigStep() && component(Badge, {
										variant: "outline",
										get children() {
											return [
												"Step ",
												() => step(),
												" of 2"
											];
										}
									})]);
									return __nsh_hv0;
								})(), () => step() === 2 && component(DialogDescription, { get children() {
									return "Fill in the configuration options for this plugin.";
								} })];
							}
						}),
						component(ScrollArea, {
							class: "max-h-[64vh]",
							get children() {
								return step() === 1 ? (() => {
									const __nsh_hv1 = element("view");
									prop(__nsh_hv1, "class", "px-6 py-5 gap-5");
									const __nsh_hv2 = element("view");
									prop(__nsh_hv2, "class", "gap-4");
									const __nsh_hv3 = element("view");
									prop(__nsh_hv3, "class", "gap-1.5");
									const __nsh_hv4 = clone(__nsh_ht0$1);
									append(__nsh_hv3, __nsh_hv4);
									insert(__nsh_hv3, component(Input, {
										get value() {
											return name();
										},
										get disabled() {
											return props.busy() || props.disabled();
										},
										onChange: ({ value }) => name.set(value),
										onSubmit: handlePrimaryAction,
										placeholder: "e.g. engineering",
										accessibilityLabel: "Space name"
									}));
									const __nsh_hv5 = element("view");
									prop(__nsh_hv5, "class", "gap-1.5");
									const __nsh_hv6 = clone(__nsh_ht1);
									append(__nsh_hv5, __nsh_hv6);
									insert(__nsh_hv5, [component(Select, {
										get items() {
											return pluginItems();
										},
										get value() {
											return selectedPluginKey();
										},
										get disabled() {
											return props.busy() || props.disabled() || props.allowed().length === 0;
										},
										onChange: ({ value }) => {
											if (value !== null) {
												selectedPluginKey.set(value);
												configValues.set({});
											}
										},
										placeholder: "Select plugin type",
										accessibilityLabel: "Plugin type",
										class: "w-full"
									}), () => selectedPlugin()?.description && (() => {
										const __nsh_hv7 = element("text");
										prop(__nsh_hv7, "class", "text-xs text-muted-foreground");
										insert(__nsh_hv7, () => selectedPlugin().description);
										return __nsh_hv7;
									})()]);
									const __nsh_hv10 = element("view");
									prop(__nsh_hv10, "class", "gap-1.5");
									const __nsh_hv11 = clone(__nsh_ht3);
									append(__nsh_hv10, __nsh_hv11);
									insert(__nsh_hv10, component(Select, {
										get items() {
											return accessItems();
										},
										get value() {
											return accessMode();
										},
										get disabled() {
											return props.busy() || props.disabled();
										},
										onChange: ({ value }) => {
											if (value === "public" || value === "membership") accessMode.set(value);
										},
										placeholder: "Choose who can access this space...",
										accessibilityLabel: "Access policy",
										class: "w-full"
									}));
									append(__nsh_hv2, __nsh_hv3);
									append(__nsh_hv2, __nsh_hv5);
									append(__nsh_hv2, __nsh_hv10);
									insert(__nsh_hv2, () => props.folders().length > 0 && (() => {
										const __nsh_hv8 = element("view");
										prop(__nsh_hv8, "class", "gap-1.5");
										const __nsh_hv9 = clone(__nsh_ht2);
										append(__nsh_hv8, __nsh_hv9);
										insert(__nsh_hv8, component(Select, {
											get items() {
												return folderItems();
											},
											get value() {
												return folderId() ?? NO_FOLDER_VALUE;
											},
											get disabled() {
												return props.busy() || props.disabled();
											},
											onChange: ({ value }) => folderId.set(!value || value === NO_FOLDER_VALUE ? null : value),
											accessibilityLabel: "Folder",
											class: "w-full"
										}));
										return __nsh_hv8;
									})(), __nsh_hv10);
									insert(__nsh_hv2, () => accessMode() === "membership" && (() => {
										const __nsh_hv12 = element("view");
										prop(__nsh_hv12, "class", "gap-2.5");
										const __nsh_hv13 = element("view");
										prop(__nsh_hv13, "class", "flex-row flex-wrap items-center gap-1.5");
										insert(__nsh_hv13, [component(Badge, {
											variant: "secondary",
											get children() {
												return "You (creator)";
											}
										}), () => chosenMembers().map((user) => (() => {
											const __nsh_hv14 = element("view");
											prop(__nsh_hv14, "role", "button");
											prop(__nsh_hv14, "onPress", () => toggleMember(user));
											prop(__nsh_hv14, "class", "flex-row items-center gap-1.5 rounded-full border border-primary/40 bg-primary/10 px-2.5 py-0.5");
											const __nsh_hv15 = element("text");
											prop(__nsh_hv15, "class", "text-xs font-medium text-primary");
											insert(__nsh_hv15, () => user.displayName);
											append(__nsh_hv14, __nsh_hv15);
											insert(__nsh_hv14, component(Icon, {
												name: "x",
												size: "xs",
												class: "text-primary"
											}));
											return __nsh_hv14;
										})())]);
										const __nsh_hv16 = element("view");
										prop(__nsh_hv16, "class", "rounded-lg border border-border bg-card/50 p-1 gap-0.5 max-h-44");
										insert(__nsh_hv16, () => userDirectory.loading() && memberList().length === 0 ? (() => {
											const __nsh_hv17 = element("view");
											prop(__nsh_hv17, "class", "flex-row items-center gap-2 px-2.5 py-2");
											const __nsh_hv18 = clone(__nsh_ht4);
											append(__nsh_hv17, __nsh_hv18);
											insert(__nsh_hv17, component(Spinner, { size: "xs" }), __nsh_hv18);
											return __nsh_hv17;
										})() : memberList().length === 0 ? clone(__nsh_ht5) : memberList().map((user) => {
											const isPicked = Boolean(selectedMembers()[user.id]);
											return (() => {
												const __nsh_hv19 = element("view");
												prop(__nsh_hv19, "role", "button");
												prop(__nsh_hv19, "onPress", () => toggleMember(user));
												prop(__nsh_hv19, "class", `flex-row items-center justify-between gap-2 px-2.5 py-1.5 rounded-md transition-colors ${isPicked ? "bg-accent" : "hover:bg-accent/50"}`);
												const __nsh_hv20 = element("view");
												prop(__nsh_hv20, "class", "flex-row items-center gap-2 min-w-0");
												const __nsh_hv21 = element("text");
												prop(__nsh_hv21, "class", "text-sm text-foreground truncate");
												insert(__nsh_hv21, () => user.displayName);
												append(__nsh_hv20, __nsh_hv21);
												insert(__nsh_hv20, component(Avatar, {
													size: "xs",
													get name() {
														return user.displayName;
													}
												}), __nsh_hv21);
												insert(__nsh_hv20, () => user.kind === "agent" && component(Badge, {
													variant: "outline",
													get children() {
														return "Agent";
													}
												}));
												append(__nsh_hv19, __nsh_hv20);
												insert(__nsh_hv19, () => isPicked && component(Icon, {
													name: "check",
													size: "sm",
													class: "text-primary"
												}));
												return __nsh_hv19;
											})();
										}));
										append(__nsh_hv12, __nsh_hv13);
										append(__nsh_hv12, __nsh_hv16);
										insert(__nsh_hv12, component(InputGroup, {
											size: "sm",
											get children() {
												return [component(InputGroupAddon, {
													align: "inlineStart",
													get children() {
														return component(Icon, { name: "search" });
													}
												}), component(Input, {
													get value() {
														return memberQuery();
													},
													onChange: ({ value }) => memberQuery.set(value),
													placeholder: "Search people or agents to invite...",
													accessibilityLabel: "Search members"
												})];
											}
										}), __nsh_hv16);
										return __nsh_hv12;
									})());
									append(__nsh_hv1, __nsh_hv2);
									insert(__nsh_hv1, () => props.error() !== null && component(Alert, {
										variant: "destructive",
										icon: "octagon-x",
										get children() {
											return component(AlertDescription, { get children() {
												return props.error();
											} });
										}
									}));
									return __nsh_hv1;
								})() : (() => {
									const __nsh_hv22 = element("view");
									prop(__nsh_hv22, "class", "px-6 py-5 gap-5");
									insert(__nsh_hv22, [component(FieldGroup, { get children() {
										return fields().map((f) => {
											const val = configValues()[f.key];
											if (f.schema.type === "boolean") return (() => {
												const __nsh_hv23 = element("view");
												prop(__nsh_hv23, "class", "flex-row items-center justify-between gap-3 py-1");
												const __nsh_hv24 = element("view");
												prop(__nsh_hv24, "class", "flex-1 min-w-0 gap-0.5");
												const __nsh_hv25 = element("text");
												prop(__nsh_hv25, "class", "text-sm font-medium text-foreground");
												insert(__nsh_hv25, [() => f.label, () => f.required ? " *" : ""]);
												append(__nsh_hv24, __nsh_hv25);
												insert(__nsh_hv24, () => f.schema.description && (() => {
													const __nsh_hv26 = element("text");
													prop(__nsh_hv26, "class", "text-xs text-muted-foreground");
													insert(__nsh_hv26, () => f.schema.description);
													return __nsh_hv26;
												})());
												append(__nsh_hv23, __nsh_hv24);
												insert(__nsh_hv23, component(Switch, {
													get checked() {
														return Boolean(val);
													},
													get disabled() {
														return props.busy() || props.disabled();
													},
													onChange: ({ checked }) => setFieldValue(f.key, checked),
													get accessibilityLabel() {
														return f.label;
													}
												}));
												return __nsh_hv23;
											})();
											if (f.schema.type === "string" && f.schema.enum && f.schema.enum.length > 0) {
												const enumItems = f.schema.enum.map((opt) => ({
													value: String(opt),
													title: String(opt)
												}));
												return component(Field, { get children() {
													return [
														component(FieldLabel, { get children() {
															return [() => f.label, () => f.required ? " *" : ""];
														} }),
														component(Select, {
															items: enumItems,
															value: typeof val === "string" ? val : null,
															get disabled() {
																return props.busy() || props.disabled();
															},
															onChange: ({ value }) => setFieldValue(f.key, value ?? ""),
															get placeholder() {
																return `Select ${f.label.toLowerCase()}`;
															},
															get accessibilityLabel() {
																return f.label;
															}
														}),
														() => f.schema.description && component(FieldDescription, { get children() {
															return f.schema.description;
														} })
													];
												} });
											}
											return component(Field, { get children() {
												return [
													component(FieldLabel, { get children() {
														return [() => f.label, () => f.required ? " *" : ""];
													} }),
													component(Input, {
														value: typeof val === "string" ? val : "",
														get disabled() {
															return props.busy() || props.disabled();
														},
														onChange: ({ value }) => setFieldValue(f.key, value),
														get placeholder() {
															return f.schema.type === "integer" || f.schema.type === "number" ? "Enter a number" : `Enter ${f.label.toLowerCase()}`;
														},
														get accessibilityLabel() {
															return f.label;
														}
													}),
													() => f.schema.description && component(FieldDescription, { get children() {
														return f.schema.description;
													} })
												];
											} });
										});
									} }), () => props.error() !== null && component(Alert, {
										variant: "destructive",
										icon: "octagon-x",
										get children() {
											return component(AlertDescription, { get children() {
												return props.error();
											} });
										}
									})]);
									return __nsh_hv22;
								})();
							}
						}),
						component(DialogFooter, {
							class: "px-6 py-4 border-t border-border bg-card/40",
							get children() {
								return [() => step() === 2 ? component(Button, {
									variant: "outline",
									get disabled() {
										return props.busy();
									},
									onPress: () => step.set(1),
									get children() {
										return "Back";
									}
								}) : component(DialogClose, { get children() {
									return "Cancel";
								} }), () => step() === 1 && hasConfigStep() ? component(Button, {
									iconEnd: "arrow-right",
									get disabled() {
										return !step1Valid();
									},
									onPress: handlePrimaryAction,
									get children() {
										return "Next";
									}
								}) : component(Button, {
									get loading() {
										return props.busy();
									},
									get disabled() {
										return !canSubmit();
									},
									onPress: () => void submit(),
									get children() {
										return props.busy() ? "Creating..." : "Create space";
									}
								})];
							}
						})
					];
				}
			});
		}
	});
}

//#endregion
//#region icons.tsx
function lucideSvg(body) {
	const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">${body}</svg>`;
	return `data:image/svg+xml,${encodeURIComponent(svg)}`;
}
const LUCIDE_ICONS = {
	hash: lucideSvg("<line x1=\"4\" x2=\"20\" y1=\"9\" y2=\"9\"/><line x1=\"4\" x2=\"20\" y1=\"15\" y2=\"15\"/><line x1=\"10\" x2=\"8\" y1=\"3\" y2=\"21\"/><line x1=\"16\" x2=\"14\" y1=\"3\" y2=\"21\"/>"),
	messageSquare: lucideSvg(`<path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"/>`),
	checkSquare: lucideSvg(`<path d="m9 11 3 3L22 4"/><path d="M21 12v7a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h11"/>`),
	layoutGrid: lucideSvg("<rect width=\"7\" height=\"7\" x=\"3\" y=\"3\" rx=\"1\"/><rect width=\"7\" height=\"7\" x=\"14\" y=\"3\" rx=\"1\"/><rect width=\"7\" height=\"7\" x=\"14\" y=\"14\" rx=\"1\"/><rect width=\"7\" height=\"7\" x=\"3\" y=\"14\" rx=\"1\"/>"),
	folder: lucideSvg(`<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>`),
	squarePen: lucideSvg("<path d=\"M12 3H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-7\"/><path d=\"M18.375 2.625a1 1 0 0 1 3 3l-9.013 9.014a2 2 0 0 1-.853.505l-2.873.84a.5.5 0 0 1-.62-.62l.84-2.873a2 2 0 0 1 .506-.852z\"/>")
};
function LucideIcon(props) {
	const size = props.size ?? 15;
	return (() => {
		const __nsh_hv0 = element("image");
		bindProp(__nsh_hv0, "src", () => LUCIDE_ICONS[props.name]);
		bindProp(__nsh_hv0, "class", () => `shrink-0 ${props.class ?? "tint-muted-foreground"}`);
		prop(__nsh_hv0, "style", {
			width: size,
			height: size
		});
		prop(__nsh_hv0, "accessibilityLabel", "");
		return __nsh_hv0;
	})();
}

//#endregion
//#region workspace.ts
function compareEntries(a, b) {
	if (a.pinned !== b.pinned) return a.pinned ? -1 : 1;
	if (a.created_at !== b.created_at) return a.created_at < b.created_at ? -1 : 1;
	return a.plugin.instance_id < b.plugin.instance_id ? -1 : a.plugin.instance_id > b.plugin.instance_id ? 1 : 0;
}
function compareFolders(a, b) {
	if (a.created_at !== b.created_at) return a.created_at < b.created_at ? -1 : 1;
	return a.id < b.id ? -1 : a.id > b.id ? 1 : 0;
}
var WorkspaceList = class WorkspaceList {
	entries;
	folders;
	activeId;
	constructor(entries, folders = /* @__PURE__ */ new Map(), activeId = null) {
		this.entries = entries;
		this.folders = folders;
		this.activeId = activeId;
	}
	static fromState(items, folderItems, previousActiveId = null, autoSelectFirst = false) {
		const entries = /* @__PURE__ */ new Map();
		for (const entry of items) entries.set(entry.plugin.instance_id, entry);
		const folders = /* @__PURE__ */ new Map();
		for (const folder of folderItems) folders.set(folder.id, folder);
		let activeId = previousActiveId && entries.has(previousActiveId) ? previousActiveId : null;
		if (activeId === null && autoSelectFirst && entries.size > 0) activeId = Array.from(entries.values()).sort(compareEntries)[0]?.plugin.instance_id ?? null;
		return new WorkspaceList(entries, folders, activeId);
	}
	isEmpty() {
		return this.entries.size === 0 && this.folders.size === 0;
	}
	active() {
		return this.activeId ? this.entries.get(this.activeId) ?? null : null;
	}
	select(instanceId) {
		return new WorkspaceList(this.entries, this.folders, instanceId);
	}
	upsert(entry) {
		const entries = new Map(this.entries);
		entries.set(entry.plugin.instance_id, entry);
		return new WorkspaceList(entries, this.folders, this.activeId ?? entry.plugin.instance_id);
	}
	remove(instanceId) {
		if (!this.entries.has(instanceId) && this.activeId !== instanceId) return this;
		const entries = new Map(this.entries);
		entries.delete(instanceId);
		let activeId = this.activeId === instanceId ? null : this.activeId;
		if (activeId === null && entries.size > 0) activeId = Array.from(entries.values()).sort(compareEntries)[0]?.plugin.instance_id ?? null;
		return new WorkspaceList(entries, this.folders, activeId);
	}
	upsertFolder(folder) {
		const folders = new Map(this.folders);
		folders.set(folder.id, folder);
		return new WorkspaceList(this.entries, folders, this.activeId);
	}
	removeFolder(id) {
		if (!this.folders.has(id)) return this;
		const folders = new Map(this.folders);
		folders.delete(id);
		return new WorkspaceList(this.entries, folders, this.activeId);
	}
	applyEvent(event) {
		switch (event.name) {
			case "workspace.entry_created": return this.upsert(event.payload);
			case "workspace.entry_deleted": return this.remove(event.payload.plugin.instance_id);
			case "workspace.folder_created": return this.upsertFolder(event.payload);
			case "workspace.folder_deleted": return this.removeFolder(event.payload.id);
		}
	}
	ordered() {
		return Array.from(this.entries.values()).sort(compareEntries);
	}
	orderedFolders() {
		return Array.from(this.folders.values()).sort(compareFolders);
	}
};
function formatError(err) {
	return err instanceof Error ? err.message : String(err);
}

//#endregion
//#region frontend.tsx
const __nsh_ht0 = template([
	"view",
	{ class: "px-4 py-6 items-center" },
	[
		"text",
		{ class: "text-xs text-muted-foreground" },
		"No matching spaces"
	]
]);
const VALID_ICON_NAMES = /* @__PURE__ */ new Set([
	"loader-circle",
	"plus",
	"arrow-right",
	"trash-2",
	"chevron-down",
	"check",
	"minus",
	"x",
	"circle-check",
	"info",
	"triangle-alert",
	"octagon-x",
	"chevron-right",
	"chevron-left",
	"ellipsis",
	"settings",
	"log-out",
	"layout-dashboard",
	"activity",
	"calendar",
	"eye",
	"eye-off",
	"search",
	"copy",
	"archive",
	"download",
	"tag",
	"user",
	"chevron-up",
	"folder",
	"file",
	"chevrons-up-down",
	"upload"
]);
function resolveIconName(icon) {
	if (icon && VALID_ICON_NAMES.has(icon)) return icon;
	return "folder";
}
function SidebarSkeleton() {
	return (() => {
		const __nsh_hv0 = element("view");
		prop(__nsh_hv0, "class", "gap-2 px-3 py-2");
		insert(__nsh_hv0, () => [
			0,
			1,
			2,
			3
		].map(() => (() => {
			const __nsh_hv1 = element("view");
			prop(__nsh_hv1, "class", "flex-row items-center gap-3 px-3 py-2");
			insert(__nsh_hv1, [component(Skeleton, { class: "size-4 rounded" }), component(Skeleton, { class: "h-3.5 flex-1 rounded" })]);
			return __nsh_hv1;
		})()));
		return __nsh_hv0;
	})();
}
function App() {
	const { rpc, linkState, currentUser, tenant, onEvent, listUsers, setRailHidden } = useCanopy();
	const selectedFolderId = signal(null);
	const filter = signal("");
	const createOpen = signal(false);
	const createFolderOpen = signal(false);
	const newFolderName = signal("");
	const collapsedFolders = signal({});
	const busy = signal(false);
	const error = signal(null);
	const visibility = signal("all");
	const sidebarNav = createNavStack(["list"]);
	const detailNav = createNavStack(["detail"]);
	const compact = () => horizontalSizeClass() === "compact";
	const isIos = platform.os === "ios";
	let hidRail = false;
	const allowed = resource(() => linkState() === "connected" ? true : null, async () => await rpc.allowed_workspace_plugins() ?? [], { initialValue: [] });
	const workspace = resource(() => linkState() === "connected" ? true : null, async () => {
		const [items, folders] = await Promise.all([rpc.list_workspaces(), rpc.list_folders()]);
		const previousActiveId = untracked(() => workspace())?.activeId ?? null;
		const autoSelect = !untracked(() => compact());
		return WorkspaceList.fromState(items ?? [], folders ?? [], previousActiveId, autoSelect);
	});
	onEvent((event) => {
		const list = workspace();
		if (list) workspace.mutate(list.applyEvent(event));
	});
	const openEntry = (entry) => {
		const list = workspace();
		if (list) workspace.mutate(list.upsert(entry).select(entry.plugin.instance_id));
		error.set(null);
		if (compact()) visibility.set("detailOnly");
	};
	const openCreateDialog = (folderId = null) => {
		selectedFolderId.set(folderId);
		error.set(null);
		createOpen.set(true);
	};
	const openCreateFolderDialog = () => {
		newFolderName.set("");
		error.set(null);
		createFolderOpen.set(true);
	};
	const toggleFolder = (folderId) => {
		const current = collapsedFolders();
		collapsedFolders.set({
			...current,
			[folderId]: !current[folderId]
		});
	};
	const createEntry = async (submission) => {
		if (busy() || linkState() !== "connected") return;
		busy.set(true);
		error.set(null);
		try {
			const created = await rpc.create(submission.name, submission.plugin.name, submission.plugin.version, submission.plugin.label, submission.folderId ?? void 0, Object.keys(submission.userConfig).length > 0 ? submission.userConfig : void 0, submission.access);
			createOpen.set(false);
			openEntry(created);
		} catch (err) {
			error.set(formatError(err));
		} finally {
			busy.set(false);
		}
	};
	const createFolder = async () => {
		const name = newFolderName().trim();
		if (!name || busy() || linkState() !== "connected") return;
		busy.set(true);
		error.set(null);
		try {
			const created = await rpc.create_folder(name);
			const list = workspace();
			if (list) workspace.mutate(list.upsertFolder(created));
			newFolderName.set("");
			createFolderOpen.set(false);
		} catch (err) {
			error.set(formatError(err));
		} finally {
			busy.set(false);
		}
	};
	const deleteEntry = async (entry) => {
		if (entry.pinned || busy() || linkState() !== "connected") return;
		busy.set(true);
		error.set(null);
		try {
			await rpc.delete(entry.plugin.instance_id);
		} catch (err) {
			error.set(formatError(err));
		} finally {
			busy.set(false);
		}
	};
	const deleteFolder = async (folder) => {
		if (busy() || linkState() !== "connected") return;
		busy.set(true);
		error.set(null);
		try {
			await rpc.delete_folder(folder.id);
		} catch (err) {
			error.set(formatError(err));
		} finally {
			busy.set(false);
		}
	};
	const entries = () => workspace()?.ordered() ?? [];
	const folders = () => workspace()?.orderedFolders() ?? [];
	const activeId = () => workspace()?.activeId ?? null;
	const activeEntry = () => workspace()?.active() ?? null;
	const isDisconnected = () => linkState() !== "connected";
	const canCreate = () => !busy() && !isDisconnected() && allowed().length > 0;
	effect(() => {
		const shouldHide = compact() && visibility() === "detailOnly";
		if (shouldHide !== hidRail) {
			hidRail = shouldHide;
			setRailHidden(shouldHide);
		}
	});
	cleanup(() => {
		if (hidRail) {
			hidRail = false;
			setRailHidden(false);
		}
	});
	const filteredEntries = () => {
		const q = filter().trim().toLowerCase();
		if (!q) return entries();
		return entries().filter((entry) => entry.name.toLowerCase().includes(q) || entry.plugin.name.toLowerCase().includes(q));
	};
	const folderIdSet = () => new Set(folders().map((f) => f.id));
	const ungroupedEntries = () => {
		const valid = folderIdSet();
		return filteredEntries().filter((entry) => !entry.folder_id || !valid.has(entry.folder_id));
	};
	const entriesForFolder = (folderId) => filteredEntries().filter((entry) => entry.folder_id === folderId);
	const renderSpaceRow = (entry) => {
		const isSelected = activeId() === entry.plugin.instance_id;
		return (() => {
			const __nsh_hv2 = element("view");
			prop(__nsh_hv2, "class", "py-0.5");
			const __nsh_hv3 = element("view");
			prop(__nsh_hv3, "role", "button");
			bindProp(__nsh_hv3, "accessibilityLabel", () => entry.name);
			prop(__nsh_hv3, "accessibilityState", { selected: isSelected });
			prop(__nsh_hv3, "onPress", () => openEntry(entry));
			prop(__nsh_hv3, "class", `group h-9 flex-row items-center gap-3 px-3.5 rounded-full border transition-colors duration-150 ${isSelected ? "bg-accent/85 border-border/90 text-foreground shadow-xs" : "border-transparent hover:bg-accent/45 text-muted-foreground hover:text-foreground"}`);
			const __nsh_hv4 = element("text");
			prop(__nsh_hv4, "class", `flex-1 min-w-0 truncate text-sm ${isSelected ? "font-medium text-foreground" : "text-muted-foreground group-hover:text-foreground"}`);
			insert(__nsh_hv4, () => entry.name);
			append(__nsh_hv3, __nsh_hv4);
			insert(__nsh_hv3, component(Icon, {
				get name() {
					return resolveIconName(entry.icon);
				},
				size: "sm",
				class: isSelected ? "text-foreground" : "text-foreground/70"
			}), __nsh_hv4);
			insert(__nsh_hv3, () => !entry.pinned && component(Button, {
				variant: "ghost",
				size: "xs",
				icon: "x",
				iconOnly: true,
				get disabled() {
					return busy() || isDisconnected();
				},
				onPress: () => void deleteEntry(entry),
				get accessibilityLabel() {
					return `Delete ${entry.name}`;
				},
				class: "size-5 opacity-0 group-hover:opacity-100 transition-opacity text-muted-foreground hover:text-foreground"
			}));
			append(__nsh_hv2, __nsh_hv3);
			return __nsh_hv2;
		})();
	};
	return (() => {
		const __nsh_hv5 = element("view");
		prop(__nsh_hv5, "class", "flex-1 bg-background");
		insert(__nsh_hv5, [
			component(SplitView, {
				class: "flex-1 bg-background",
				get columnVisibility() {
					return visibility();
				},
				sidebarWidth: {
					min: 220,
					ideal: 268,
					max: 360
				},
				onColumnVisibilityChange: ({ columnVisibility }) => visibility.set(columnVisibility),
				get sidebar() {
					return component(NavStack, {
						state: sidebarNav,
						get children() {
							return () => component(NavPage, {
								get title() {
									return tenant()?.name ?? "Canopy";
								},
								headerClass: "bg-background text-foreground tint-primary",
								get children() {
									return (() => {
										const __nsh_hv6 = element("view");
										prop(__nsh_hv6, "class", "flex-1 bg-background border-r border-border");
										const __nsh_hv7 = element("view");
										prop(__nsh_hv7, "class", "h-12 flex-row items-center justify-between px-4 border-b border-border/60");
										const __nsh_hv8 = element("view");
										prop(__nsh_hv8, "class", "flex-row items-center gap-2 min-w-0");
										const __nsh_hv9 = element("text");
										prop(__nsh_hv9, "class", "text-base font-semibold text-foreground tracking-tight truncate");
										insert(__nsh_hv9, () => tenant()?.name ?? "Canopy");
										append(__nsh_hv8, __nsh_hv9);
										insert(__nsh_hv8, () => isDisconnected() && component(Badge, {
											variant: "outline",
											get children() {
												return "Offline";
											}
										}));
										const __nsh_hv10 = element("view");
										prop(__nsh_hv10, "class", "flex-row items-center gap-0.5");
										insert(__nsh_hv10, [component(Button, {
											variant: "ghost",
											size: "sm",
											icon: "folder",
											iconOnly: true,
											get disabled() {
												return busy() || isDisconnected();
											},
											onPress: openCreateFolderDialog,
											tooltip: "New folder",
											accessibilityLabel: "Create folder",
											class: "size-8 text-foreground/75 hover:text-foreground"
										}), component(Button, {
											variant: "ghost",
											size: "sm",
											iconOnly: true,
											get disabled() {
												return !canCreate();
											},
											onPress: () => openCreateDialog(null),
											tooltip: "New space",
											accessibilityLabel: "Create space",
											class: "size-8 text-foreground/80 hover:text-foreground",
											get children() {
												return component(LucideIcon, {
													name: "squarePen",
													size: 17,
													class: "tint-foreground/80"
												});
											}
										})]);
										append(__nsh_hv7, __nsh_hv8);
										append(__nsh_hv7, __nsh_hv10);
										const __nsh_hv11 = element("view");
										prop(__nsh_hv11, "class", "px-3 pt-2.5 pb-2");
										insert(__nsh_hv11, component(InputGroup, {
											size: "sm",
											get children() {
												return [
													component(InputGroupAddon, {
														align: "inlineStart",
														get children() {
															return component(Icon, { name: "search" });
														}
													}),
													component(Input, {
														get value() {
															return filter();
														},
														onChange: ({ value }) => filter.set(value),
														placeholder: "Filter...",
														accessibilityLabel: "Filter spaces"
													}),
													() => filter().length > 0 && component(InputGroupAddon, {
														align: "inlineEnd",
														get children() {
															return component(Button, {
																variant: "ghost",
																size: "xs",
																icon: "x",
																iconOnly: true,
																onPress: () => filter.set(""),
																accessibilityLabel: "Clear filter",
																class: "size-5"
															});
														}
													})
												];
											}
										}));
										append(__nsh_hv6, __nsh_hv7);
										append(__nsh_hv6, __nsh_hv11);
										insert(__nsh_hv6, [
											() => error() !== null && (() => {
												const __nsh_hv12 = element("view");
												prop(__nsh_hv12, "class", "px-3 pb-2");
												insert(__nsh_hv12, component(Alert, {
													variant: "destructive",
													icon: "octagon-x",
													get children() {
														return component(AlertDescription, { get children() {
															return error();
														} });
													}
												}));
												return __nsh_hv12;
											})(),
											() => workspace.error() !== void 0 && (() => {
												const __nsh_hv13 = element("view");
												prop(__nsh_hv13, "class", "px-3 pb-2");
												insert(__nsh_hv13, component(Alert, {
													variant: "destructive",
													icon: "octagon-x",
													get children() {
														return component(AlertDescription, { get children() {
															return ["Couldn’t load spaces: ", () => formatError(workspace.error())];
														} });
													}
												}));
												return __nsh_hv13;
											})(),
											() => !workspace() && (workspace.loading() || isDisconnected()) && component(SidebarSkeleton, {}),
											() => workspace() !== void 0 && workspace().isEmpty() && component(Empty, {
												class: "flex-none mx-3 my-2 p-4 border rounded-xl",
												get children() {
													return [component(EmptyHeader, { get children() {
														return [component(EmptyTitle, { get children() {
															return "No spaces yet";
														} }), component(EmptyDescription, { get children() {
															return "Create your first channel or tool space.";
														} })];
													} }), component(EmptyContent, { get children() {
														return component(Button, {
															size: "sm",
															icon: "plus",
															get disabled() {
																return !canCreate();
															},
															onPress: () => openCreateDialog(null),
															get children() {
																return "New space";
															}
														});
													} })];
												}
											}),
											() => workspace() !== void 0 && !workspace().isEmpty() && filter().trim().length > 0 && filteredEntries().length === 0 && clone(__nsh_ht0),
											() => workspace() !== void 0 && !workspace().isEmpty() && (() => {
												const __nsh_hv14 = element("scroll");
												prop(__nsh_hv14, "class", "flex-1");
												prop(__nsh_hv14, "contentClass", "px-3 py-1 gap-0.5");
												insert(__nsh_hv14, [() => ungroupedEntries().map(renderSpaceRow), () => folders().map((folder) => {
													const items = entriesForFolder(folder.id);
													const isFiltering = filter().trim().length > 0;
													const isCollapsed = !isFiltering && Boolean(collapsedFolders()[folder.id]);
													if (isFiltering && items.length === 0) return null;
													return (() => {
														const __nsh_hv15 = element("view");
														prop(__nsh_hv15, "class", "pt-3 gap-0.5");
														const __nsh_hv16 = element("view");
														prop(__nsh_hv16, "class", "group flex-row items-center gap-1 px-2.5 py-1 rounded-md hover:bg-accent/30 transition-colors");
														const __nsh_hv17 = element("view");
														prop(__nsh_hv17, "role", "button");
														bindProp(__nsh_hv17, "accessibilityLabel", () => `Toggle ${folder.name} folder`);
														prop(__nsh_hv17, "accessibilityState", { expanded: !isCollapsed });
														prop(__nsh_hv17, "onPress", () => toggleFolder(folder.id));
														prop(__nsh_hv17, "class", "flex-1 min-w-0 flex-row items-center gap-1.5");
														const __nsh_hv18 = element("text");
														prop(__nsh_hv18, "class", "text-xs font-medium text-muted-foreground truncate");
														insert(__nsh_hv18, () => folder.name);
														append(__nsh_hv17, __nsh_hv18);
														insert(__nsh_hv17, component(Icon, {
															name: isCollapsed ? "chevron-right" : "chevron-down",
															size: "xs",
															class: "text-muted-foreground shrink-0"
														}), __nsh_hv18);
														insert(__nsh_hv17, () => isCollapsed && items.length > 0 && (() => {
															const __nsh_hv19 = element("text");
															prop(__nsh_hv19, "class", "text-xs font-mono text-muted-foreground/70 tabular-nums");
															insert(__nsh_hv19, () => String(items.length));
															return __nsh_hv19;
														})());
														append(__nsh_hv16, __nsh_hv17);
														insert(__nsh_hv16, [component(Button, {
															variant: "ghost",
															size: "xs",
															icon: "plus",
															iconOnly: true,
															get disabled() {
																return !canCreate();
															},
															onPress: () => openCreateDialog(folder.id),
															get tooltip() {
																return `Add space to ${folder.name}`;
															},
															get accessibilityLabel() {
																return `Add space to ${folder.name}`;
															},
															class: "size-5 opacity-0 group-hover:opacity-100 transition-opacity text-muted-foreground hover:text-foreground"
														}), component(Button, {
															variant: "ghost",
															size: "xs",
															icon: "x",
															iconOnly: true,
															get disabled() {
																return busy() || isDisconnected();
															},
															onPress: () => void deleteFolder(folder),
															get tooltip() {
																return `Delete ${folder.name}`;
															},
															get accessibilityLabel() {
																return `Delete ${folder.name}`;
															},
															class: "size-5 opacity-0 group-hover:opacity-100 transition-opacity text-muted-foreground hover:text-foreground"
														})]);
														append(__nsh_hv15, __nsh_hv16);
														insert(__nsh_hv15, () => !isCollapsed && items.map(renderSpaceRow));
														return __nsh_hv15;
													})();
												})]);
												return __nsh_hv14;
											})()
										]);
										return __nsh_hv6;
									})();
								}
							});
						}
					});
				},
				get detail() {
					return component(NavStack, {
						state: detailNav,
						get children() {
							return () => component(NavPage, {
								get title() {
									return activeEntry()?.name ?? "Workspace";
								},
								headerClass: "bg-card text-foreground tint-primary",
								get children() {
									return (() => {
										const __nsh_hv20 = element("view");
										prop(__nsh_hv20, "class", "flex-1 bg-card");
										insert(__nsh_hv20, [
											() => !isIos && compact() && (() => {
												const __nsh_hv21 = element("view");
												prop(__nsh_hv21, "class", "h-12 flex-row items-center gap-2 px-2 border-b border-border bg-card");
												insert(__nsh_hv21, [component(Button, {
													variant: "ghost",
													size: "xs",
													icon: "chevron-left",
													onPress: () => visibility.set("all"),
													get children() {
														return tenant()?.name ?? "Spaces";
													}
												}), () => activeEntry() && (() => {
													const __nsh_hv22 = element("text");
													prop(__nsh_hv22, "class", "text-base font-semibold text-foreground truncate");
													insert(__nsh_hv22, () => activeEntry().name);
													return __nsh_hv22;
												})()]);
												return __nsh_hv21;
											})(),
											() => !isIos && !compact() && activeEntry() && (() => {
												const __nsh_hv23 = element("view");
												prop(__nsh_hv23, "class", "h-12 flex-row items-center gap-2 px-4 bg-card");
												const __nsh_hv24 = element("text");
												prop(__nsh_hv24, "class", "text-base font-semibold text-foreground truncate");
												insert(__nsh_hv24, () => activeEntry().name);
												append(__nsh_hv23, __nsh_hv24);
												insert(__nsh_hv23, component(Icon, {
													get name() {
														return resolveIconName(activeEntry().icon);
													},
													size: "md",
													class: "text-foreground/80"
												}), __nsh_hv24);
												return __nsh_hv23;
											})(),
											() => activeEntry() ? component(PluginSurface, {
												get instanceId() {
													return activeEntry().plugin.instance_id;
												},
												get name() {
													return activeEntry().plugin.name;
												},
												get version() {
													return activeEntry().plugin.version;
												},
												class: "flex-1"
											}) : component(Empty, {
												class: "flex-1",
												get children() {
													return [component(EmptyHeader, { get children() {
														return [
															component(EmptyMedia, {
																variant: "icon",
																get children() {
																	return component(Icon, { name: "layout-dashboard" });
																}
															}),
															component(EmptyTitle, { get children() {
																return "No space selected";
															} }),
															component(EmptyDescription, { get children() {
																return "Choose a space from the sidebar or create a new one to get started.";
															} })
														];
													} }), component(EmptyContent, { get children() {
														return component(Button, {
															icon: "plus",
															get disabled() {
																return !canCreate();
															},
															onPress: () => openCreateDialog(null),
															get children() {
																return "New space";
															}
														});
													} })];
												}
											})
										]);
										return __nsh_hv20;
									})();
								}
							});
						}
					});
				}
			}),
			component(CreateSpaceDialog, {
				open: createOpen,
				onOpenChange: (open) => createOpen.set(open),
				allowed,
				folders,
				initialFolderId: selectedFolderId,
				tenantName: () => tenant()?.name ?? "this workspace",
				currentUserId: () => currentUser()?.id ?? null,
				busy,
				disabled: isDisconnected,
				error,
				listUsers,
				onCreate: createEntry
			}),
			component(Dialog, {
				get open() {
					return createFolderOpen();
				},
				onOpenChange: ({ open }) => createFolderOpen.set(open),
				get children() {
					return component(DialogContent, {
						class: "max-w-sm",
						get children() {
							return [
								component(DialogHeader, { get children() {
									return [component(DialogTitle, { get children() {
										return "New folder";
									} }), component(DialogDescription, { get children() {
										return "Group related channels and tools in a collapsible sidebar section.";
									} })];
								} }),
								component(FieldGroup, { get children() {
									return component(Field, { get children() {
										return [component(FieldLabel, { get children() {
											return "Folder name";
										} }), component(Input, {
											get value() {
												return newFolderName();
											},
											get disabled() {
												return busy() || isDisconnected();
											},
											onChange: ({ value }) => newFolderName.set(value),
											onSubmit: () => void createFolder(),
											placeholder: "e.g. Engineering",
											accessibilityLabel: "Folder name"
										})];
									} });
								} }),
								component(DialogFooter, { get children() {
									return [component(DialogClose, { get children() {
										return "Cancel";
									} }), component(Button, {
										get loading() {
											return busy();
										},
										get disabled() {
											return !newFolderName().trim() || busy() || isDisconnected();
										},
										onPress: () => void createFolder(),
										get children() {
											return busy() ? "Creating..." : "Create folder";
										}
									})];
								} })
							];
						}
					});
				}
			})
		]);
		return __nsh_hv5;
	})();
}
mount(() => component(CanopyProvider, { get children() {
	return component(App, {});
} }));

//#endregion