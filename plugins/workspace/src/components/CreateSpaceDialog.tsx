import { effect, resource, signal, Text, View } from "nsh";
import {
  Alert,
  AlertDescription,
  Avatar,
  Badge,
  Button,
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  Field,
  FieldDescription,
  FieldGroup,
  FieldLabel,
  Icon,
  Input,
  InputGroup,
  InputGroupAddon,
  ScrollArea,
  Select,
  Separator,
  Spinner,
  Switch,
} from "nsh-longbridge";
import type { UserPage, UserProfile, UserQuery } from "@canopy/plugin-sdk/client";
import type { AccessPolicy, JsonSchema } from "@canopy/plugin-sdk/server";
import type { AllowedPluginDescriptor, WorkspaceFolder } from "../service";

type AccessModeChoice = "public" | "membership";

interface SchemaField {
  key: string;
  label: string;
  schema: JsonSchema;
  required: boolean;
}

export interface CreateSpaceSubmission {
  name: string;
  plugin: AllowedPluginDescriptor;
  folderId: string | null;
  userConfig: Record<string, unknown>;
  access: AccessPolicy;
}

export interface CreateSpaceDialogProps {
  open: () => boolean;
  onOpenChange: (open: boolean) => void;
  allowed: () => AllowedPluginDescriptor[];
  folders: () => WorkspaceFolder[];
  initialFolderId: () => string | null;
  tenantName: () => string;
  currentUserId: () => string | null;
  busy: () => boolean;
  disabled: () => boolean;
  error: () => string | null;
  listUsers: (query?: UserQuery) => Promise<UserPage>;
  onCreate: (submission: CreateSpaceSubmission) => Promise<void>;
}

const NO_FOLDER_VALUE = "__none__";

function humanizeKey(key: string): string {
  return key
    .replace(/[_-]+/g, " ")
    .replace(/\b\w/g, (ch) => ch.toUpperCase());
}

function editableFieldsForPlugin(plugin: AllowedPluginDescriptor | null): SchemaField[] {
  const schema = plugin?.config_schema;

  if (!schema || schema.type !== "object" || !schema.properties) {
    return [];
  }

  const locked = plugin?.config ?? {};
  const requiredSet = new Set(schema.required ?? []);
  const fields: SchemaField[] = [];

  for (const [key, propSchema] of Object.entries(schema.properties)) {
    if (key in locked) {
      continue;
    }

    if (
      propSchema.type !== "string" &&
      propSchema.type !== "number" &&
      propSchema.type !== "integer" &&
      propSchema.type !== "boolean"
    ) {
      continue;
    }

    fields.push({
      key,
      label: humanizeKey(key),
      schema: propSchema,
      required: requiredSet.has(key),
    });
  }

  return fields;
}

export function CreateSpaceDialog(props: CreateSpaceDialogProps) {
  const step = signal<1 | 2>(1);
  const name = signal("");
  const selectedPluginKey = signal<string>("0");
  const folderId = signal<string | null>(null);
  const configValues = signal<Record<string, unknown>>({});
  const accessMode = signal<AccessModeChoice>("public");
  const memberQuery = signal("");
  const selectedMembers = signal<Record<string, UserProfile>>({});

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

  const selectedPlugin = (): AllowedPluginDescriptor | null => {
    const plugins = props.allowed();

    if (plugins.length === 0) {
      return null;
    }

    const idx = Number.parseInt(selectedPluginKey(), 10);

    return plugins[Number.isFinite(idx) && idx >= 0 && idx < plugins.length ? idx : 0] ?? null;
  };

  const fields = () => editableFieldsForPlugin(selectedPlugin());
  const hasConfigStep = () => fields().length > 0;

  const userDirectory = resource(
    () => (props.open() && step() === 1 && accessMode() === "membership" ? memberQuery().trim() : null),
    async (query) => {
      const page = await props.listUsers(query ? { query, limit: 12 } : { limit: 12 });

      return page.users;
    },
    { initialValue: [] as UserProfile[] },
  );

  const setFieldValue = (key: string, value: unknown) => {
    configValues.set({ ...configValues(), [key]: value });
  };

  const toggleMember = (user: UserProfile) => {
    const current = { ...selectedMembers() };

    if (current[user.id]) {
      delete current[user.id];
    } else {
      current[user.id] = user;
    }

    selectedMembers.set(current);
  };

  const buildUserConfig = (): { valid: boolean; config: Record<string, unknown> } => {
    const out: Record<string, unknown> = {};
    const values = configValues();

    for (const f of fields()) {
      const raw = values[f.key];

      if (f.schema.type === "boolean") {
        if (typeof raw === "boolean") {
          out[f.key] = raw;
        } else if (f.required) {
          out[f.key] = false;
        }
        continue;
      }

      if (f.schema.type === "number" || f.schema.type === "integer") {
        const str = typeof raw === "string" ? raw.trim() : "";

        if (str.length === 0) {
          if (f.required) {
            return { valid: false, config: {} };
          }
          continue;
        }

        const parsed = f.schema.type === "integer" ? Number.parseInt(str, 10) : Number(str);

        if (!Number.isFinite(parsed)) {
          return { valid: false, config: {} };
        }

        out[f.key] = parsed;
        continue;
      }

      const str = typeof raw === "string" ? raw.trim() : "";

      if (str.length === 0) {
        if (f.required) {
          return { valid: false, config: {} };
        }
        continue;
      }

      out[f.key] = str;
    }

    return { valid: true, config: out };
  };

  const step1Valid = () =>
    Boolean(name().trim()) &&
    selectedPlugin() !== null &&
    !props.busy() &&
    !props.disabled();

  const canSubmit = () => step1Valid() && buildUserConfig().valid;

  const submit = async () => {
    const plugin = selectedPlugin();
    const mode = accessMode();
    const { valid, config } = buildUserConfig();

    if (!plugin || !mode || !valid || !name().trim() || props.busy() || props.disabled()) {
      return;
    }

    const access: AccessPolicy =
      mode === "public"
        ? { type: "public" }
        : { type: "membership", users: Object.keys(selectedMembers()) };

    await props.onCreate({
      name: name().trim(),
      plugin,
      folderId: folderId(),
      userConfig: config,
      access,
    });
  };

  const handlePrimaryAction = () => {
    if (step() === 1 && hasConfigStep()) {
      if (step1Valid()) {
        step.set(2);
      }
      return;
    }

    void submit();
  };

  const pluginItems = () =>
    props.allowed().map((plugin, idx) => ({
      value: String(idx),
      title: plugin.label ? `${plugin.label} (${plugin.name})` : `${plugin.name} v${plugin.version}`,
    }));

  const folderItems = () => [
    { value: NO_FOLDER_VALUE, title: "Root" },
    ...props.folders().map((f) => ({ value: f.id, title: f.name })),
  ];

  const accessItems = () => [
    { value: "public", title: `Everyone in ${props.tenantName()} can access` },
    { value: "membership", title: `Specific people in ${props.tenantName()} can access` },
  ];

  const memberList = () =>
    (userDirectory() ?? []).filter((u) => !props.currentUserId() || u.id !== props.currentUserId());

  const chosenMembers = () => Object.values(selectedMembers());

  return (
    <Dialog open={props.open()} onOpenChange={({ open }) => props.onOpenChange(open)}>
      <DialogContent class="max-w-lg w-full p-0 gap-0 overflow-hidden">
        <DialogHeader class="px-6 pt-5 pb-4 border-b border-border bg-card/40">
          <View class="flex-row items-center justify-between gap-2">
            <DialogTitle>
              {step() === 1
                ? "New space"
                : `Configure ${selectedPlugin()?.label ?? selectedPlugin()?.name ?? "space"}`}
            </DialogTitle>
            {hasConfigStep() && (
              <Badge variant="outline">Step {step()} of 2</Badge>
            )}
          </View>
          {step() === 2 && (
            <DialogDescription>
              Fill in the configuration options for this plugin.
            </DialogDescription>
          )}
        </DialogHeader>

        <ScrollArea class="max-h-[64vh]">
          {step() === 1 ? (
            <View class="px-6 py-5 gap-5">
              <View class="gap-4">
                <View class="gap-1.5">
                  <Text class="text-sm font-medium text-foreground">Name</Text>
                  <Input
                    value={name()}
                    disabled={props.busy() || props.disabled()}
                    onChange={({ value }) => name.set(value)}
                    onSubmit={handlePrimaryAction}
                    placeholder="e.g. engineering"
                    accessibilityLabel="Space name"
                  />
                </View>

                <View class="gap-1.5">
                  <Text class="text-sm font-medium text-foreground">Plugin type</Text>
                  <Select
                    items={pluginItems()}
                    value={selectedPluginKey()}
                    disabled={props.busy() || props.disabled() || props.allowed().length === 0}
                    onChange={({ value }) => {
                      if (value !== null) {
                        selectedPluginKey.set(value);
                        configValues.set({});
                      }
                    }}
                    placeholder="Select plugin type"
                    accessibilityLabel="Plugin type"
                    class="w-full"
                  />
                  {selectedPlugin()?.description && (
                    <Text class="text-xs text-muted-foreground">
                      {selectedPlugin()!.description}
                    </Text>
                  )}
                </View>

                {props.folders().length > 0 && (
                  <View class="gap-1.5">
                    <Text class="text-sm font-medium text-foreground">Folder</Text>
                    <Select
                      items={folderItems()}
                      value={folderId() ?? NO_FOLDER_VALUE}
                      disabled={props.busy() || props.disabled()}
                      onChange={({ value }) =>
                        folderId.set(!value || value === NO_FOLDER_VALUE ? null : value)
                      }
                      accessibilityLabel="Folder"
                      class="w-full"
                    />
                  </View>
                )}

                <View class="gap-1.5">
                  <Text class="text-sm font-medium text-foreground">Access control</Text>
                  <Select
                    items={accessItems()}
                    value={accessMode()}
                    disabled={props.busy() || props.disabled()}
                    onChange={({ value }) => {
                      if (value === "public" || value === "membership") {
                        accessMode.set(value);
                      }
                    }}
                    placeholder="Choose who can access this space..."
                    accessibilityLabel="Access policy"
                    class="w-full"
                  />
                </View>

                {accessMode() === "membership" && (
                  <View class="gap-2.5">
                    <View class="flex-row flex-wrap items-center gap-1.5">
                      <Badge variant="secondary">You (creator)</Badge>
                      {chosenMembers().map((user) => (
                        <View
                          role="button"
                          onPress={() => toggleMember(user)}
                          class="flex-row items-center gap-1.5 rounded-full border border-primary/40 bg-primary/10 px-2.5 py-0.5"
                        >
                          <Text class="text-xs font-medium text-primary">{user.displayName}</Text>
                          <Icon name="x" size="xs" class="text-primary" />
                        </View>
                      ))}
                    </View>

                    <InputGroup size="sm">
                      <InputGroupAddon align="inlineStart">
                        <Icon name="search" />
                      </InputGroupAddon>
                      <Input
                        value={memberQuery()}
                        onChange={({ value }) => memberQuery.set(value)}
                        placeholder="Search people or agents to invite..."
                        accessibilityLabel="Search members"
                      />
                    </InputGroup>

                    <View class="rounded-lg border border-border bg-card/50 p-1 gap-0.5 max-h-44">
                      {userDirectory.loading() && memberList().length === 0 ? (
                        <View class="flex-row items-center gap-2 px-2.5 py-2">
                          <Spinner size="xs" />
                          <Text class="text-xs text-muted-foreground">Loading members...</Text>
                        </View>
                      ) : memberList().length === 0 ? (
                        <Text class="text-xs text-muted-foreground px-2.5 py-2">
                          No matching users
                        </Text>
                      ) : (
                        memberList().map((user) => {
                          const isPicked = Boolean(selectedMembers()[user.id]);

                          return (
                            <View
                              role="button"
                              onPress={() => toggleMember(user)}
                              class={`flex-row items-center justify-between gap-2 px-2.5 py-1.5 rounded-md transition-colors ${
                                isPicked ? "bg-accent" : "hover:bg-accent/50"
                              }`}
                            >
                              <View class="flex-row items-center gap-2 min-w-0">
                                <Avatar size="xs" name={user.displayName} />
                                <Text class="text-sm text-foreground truncate">
                                  {user.displayName}
                                </Text>
                                {user.kind === "agent" && (
                                  <Badge variant="outline">Agent</Badge>
                                )}
                              </View>
                              {isPicked && <Icon name="check" size="sm" class="text-primary" />}
                            </View>
                          );
                        })
                      )}
                    </View>
                  </View>
                )}
              </View>

              {props.error() !== null && (
                <Alert variant="destructive" icon="octagon-x">
                  <AlertDescription>{props.error()}</AlertDescription>
                </Alert>
              )}
            </View>
          ) : (
            <View class="px-6 py-5 gap-5">
              <FieldGroup>
                {fields().map((f) => {
                  const val = configValues()[f.key];

                  if (f.schema.type === "boolean") {
                    return (
                      <View class="flex-row items-center justify-between gap-3 py-1">
                        <View class="flex-1 min-w-0 gap-0.5">
                          <Text class="text-sm font-medium text-foreground">
                            {f.label}
                            {f.required ? " *" : ""}
                          </Text>
                          {f.schema.description && (
                            <Text class="text-xs text-muted-foreground">
                              {f.schema.description}
                            </Text>
                          )}
                        </View>
                        <Switch
                          checked={Boolean(val)}
                          disabled={props.busy() || props.disabled()}
                          onChange={({ checked }) => setFieldValue(f.key, checked)}
                          accessibilityLabel={f.label}
                        />
                      </View>
                    );
                  }

                  if (f.schema.type === "string" && f.schema.enum && f.schema.enum.length > 0) {
                    const enumItems = f.schema.enum.map((opt) => ({
                      value: String(opt),
                      title: String(opt),
                    }));

                    return (
                      <Field>
                        <FieldLabel>
                          {f.label}
                          {f.required ? " *" : ""}
                        </FieldLabel>
                        <Select
                          items={enumItems}
                          value={typeof val === "string" ? val : null}
                          disabled={props.busy() || props.disabled()}
                          onChange={({ value }) => setFieldValue(f.key, value ?? "")}
                          placeholder={`Select ${f.label.toLowerCase()}`}
                          accessibilityLabel={f.label}
                        />
                        {f.schema.description && (
                          <FieldDescription>{f.schema.description}</FieldDescription>
                        )}
                      </Field>
                    );
                  }

                  return (
                    <Field>
                      <FieldLabel>
                        {f.label}
                        {f.required ? " *" : ""}
                      </FieldLabel>
                      <Input
                        value={typeof val === "string" ? val : ""}
                        disabled={props.busy() || props.disabled()}
                        onChange={({ value }) => setFieldValue(f.key, value)}
                        placeholder={
                          f.schema.type === "integer" || f.schema.type === "number"
                            ? "Enter a number"
                            : `Enter ${f.label.toLowerCase()}`
                        }
                        accessibilityLabel={f.label}
                      />
                      {f.schema.description && (
                        <FieldDescription>{f.schema.description}</FieldDescription>
                      )}
                    </Field>
                  );
                })}
              </FieldGroup>

              {props.error() !== null && (
                <Alert variant="destructive" icon="octagon-x">
                  <AlertDescription>{props.error()}</AlertDescription>
                </Alert>
              )}
            </View>
          )}
        </ScrollArea>

        <DialogFooter class="px-6 py-4 border-t border-border bg-card/40">
          {step() === 2 ? (
            <Button
              variant="outline"
              disabled={props.busy()}
              onPress={() => step.set(1)}
            >
              Back
            </Button>
          ) : (
            <DialogClose>Cancel</DialogClose>
          )}

          {step() === 1 && hasConfigStep() ? (
            <Button
              iconEnd="arrow-right"
              disabled={!step1Valid()}
              onPress={handlePrimaryAction}
            >
              Next
            </Button>
          ) : (
            <Button
              loading={props.busy()}
              disabled={!canSubmit()}
              onPress={() => void submit()}
            >
              {props.busy() ? "Creating..." : "Create space"}
            </Button>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
