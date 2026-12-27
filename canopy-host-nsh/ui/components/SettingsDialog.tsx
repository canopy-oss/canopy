import { platform, signal, Text, View } from "nsh";
import {
  Avatar,
  AvatarBadge,
  Badge,
  Button,
  Card,
  CardContent,
  DescriptionDetails,
  DescriptionItem,
  DescriptionList,
  DescriptionTerm,
  Dialog,
  DialogContent,
  DialogTitle,
  Input,
  ScrollArea,
  Separator,
  Slider,
  Tabs,
  TabsList,
  TabsTrigger,
} from "nsh-longbridge";
import type { ThemePatch } from "../host";
import { ShellIcon, type ShellIconName } from "../icons";
import type {
  ShellState,
  ThemeAppearanceMode,
  ThemeDensity,
  ThemeRadius,
} from "../types";

type SettingsSection = "look-and-feel" | "account";

const APPEARANCE_OPTIONS: {
  id: ThemeAppearanceMode;
  label: string;
  icon: ShellIconName;
}[] = [
  { id: "system", label: "System", icon: "monitor" },
  { id: "light", label: "Light", icon: "sun" },
  { id: "dark", label: "Dark", icon: "moon" },
];

const DENSITY_OPTIONS: {
  id: ThemeDensity;
  label: string;
  gap: number;
  barHeight: number;
}[] = [
  { id: "default", label: "Default", gap: 5, barHeight: 5 },
  { id: "compact", label: "Compact", gap: 2.5, barHeight: 4 },
];

const RADIUS_OPTIONS: {
  id: ThemeRadius;
  label: string;
  cornerRadius: number;
  barRadius: number;
}[] = [
  { id: "sharp", label: "Sharp", cornerRadius: 2, barRadius: 1 },
  { id: "default", label: "Default", cornerRadius: 8, barRadius: 4 },
  { id: "rounded", label: "Rounded", cornerRadius: 14, barRadius: 999 },
];

export function SettingsDialog(props: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  state: () => ShellState;
  onUpdateTheme: (patch: ThemePatch) => void;
}) {
  const section = signal<SettingsSection>("look-and-feel");
  const isTerminal = platform.idiom === "terminal";

  const currentProfile = () => {
    const selected = props.state().selectedProfile;

    if (!selected) {
      return null;
    }

    return props.state().profiles.find((p) => p.name === selected) ?? null;
  };

  const activeThemeName = () => {
    const id = props.state().themeId;

    return props.state().themes.find((t) => t.id === id)?.name ?? id;
  };

  const activeDensityLabel = () => {
    const id = props.state().themeDensity;

    return DENSITY_OPTIONS.find((d) => d.id === id)?.label ?? id;
  };

  const activeRadiusLabel = () => {
    const id = props.state().themeRadius;

    return RADIUS_OPTIONS.find((r) => r.id === id)?.label ?? id;
  };

  const navItem = (id: SettingsSection, label: string, icon: ShellIconName) => {
    const active = section() === id;

    return (
      <View
        role="button"
        accessibilityLabel={label}
        accessibilityState={{ selected: active }}
        onPress={() => section.set(id)}
        class={`h-8 flex-row items-center gap-2.5 px-2.5 rounded-lg transition-colors duration-150 ${
          active
            ? "bg-accent text-foreground"
            : "hover:bg-accent/50 text-muted-foreground hover:text-foreground"
        }`}
      >
        <ShellIcon
          name={icon}
          size={14}
          class={active ? "tint-foreground" : "tint-muted-foreground"}
        />
        <Text
          class={`flex-1 text-sm ${
            active ? "font-medium text-foreground" : "text-muted-foreground"
          }`}
        >
          {label}
        </Text>
        {active && <View class="size-1.5 rounded-full bg-primary shrink-0" />}
      </View>
    );
  };

  return (
    <Dialog
      open={props.open}
      onOpenChange={({ open }) => props.onOpenChange(open)}
    >
      <DialogContent class="max-w-3xl w-full p-0 gap-0 overflow-hidden">
        <View class="h-12 flex-row items-center justify-between px-5 border-b border-border bg-card/50 terminal:h-auto terminal:px-2 terminal:py-0">
          <DialogTitle>Settings</DialogTitle>
        </View>

        <View class="flex-row h-[580px] bg-background terminal:h-auto terminal:max-h-[80vh]">
          <View class="w-48 shrink-0 border-r border-border bg-card/40 p-2.5 gap-1 terminal:w-36 terminal:bg-transparent terminal:p-1 terminal:gap-0">
            {navItem("look-and-feel", "Look & Feel", "palette")}
            {navItem("account", "Account", "user")}
          </View>

          <ScrollArea class="flex-1">
            {section() === "look-and-feel" ? (
              <View class="p-6 gap-6 terminal:p-2 terminal:gap-2">
                <View class="gap-1">
                  <Text class="text-base font-semibold text-foreground">
                    Look & Feel
                  </Text>
                  <Text class="text-xs text-muted-foreground">
                    Customize appearance, color preset, density, corner radius, and font size. Saved automatically on this device.
                  </Text>
                </View>

                <View class="flex-row items-center justify-between gap-4">
                  <View class="gap-0.5 flex-1">
                    <Text class="text-sm font-medium text-foreground">
                      Appearance
                    </Text>
                    <Text class="text-xs text-muted-foreground">
                      Choose light or dark mode, or follow your OS.
                    </Text>
                  </View>

                  <Tabs
                    value={props.state().themeAppearance}
                    onChange={({ value }) =>
                      props.onUpdateTheme({ appearance: value as ThemeAppearanceMode })
                    }
                  >
                    <TabsList size="sm" accessibilityLabel="Appearance">
                      {APPEARANCE_OPTIONS.map((opt) => {
                        const active = props.state().themeAppearance === opt.id;

                        return (
                          <TabsTrigger value={opt.id} class="gap-1.5 px-2.5">
                            {!isTerminal && (
                              <ShellIcon
                                name={opt.icon}
                                size={13}
                                class={active ? "tint-foreground" : "tint-muted-foreground"}
                              />
                            )}
                            <Text class="text-xs font-medium">{opt.label}</Text>
                          </TabsTrigger>
                        );
                      })}
                    </TabsList>
                  </Tabs>
                </View>

                <Separator />

                <View class="gap-3.5">
                  <View class="flex-row items-center justify-between">
                    <View class="gap-0.5">
                      <Text class="text-sm font-medium text-foreground">
                        Color Preset
                      </Text>
                      <Text class="text-xs text-muted-foreground">
                        Official nsh-longbridge palettes with paired light and dark accents.
                      </Text>
                    </View>
                    <Text class="text-xs font-medium text-muted-foreground">
                      {activeThemeName()}
                    </Text>
                  </View>

                  <View
                    class="flex-row flex-wrap gap-3.5 pt-1"
                    role="radiogroup"
                    accessibilityLabel="Color preset"
                  >
                    {props.state().themes.map((theme) => {
                      const active = props.state().themeId === theme.id;

                      return (
                        <View
                          role="radio"
                          accessibilityLabel={theme.name}
                          accessibilityState={{ checked: active }}
                          onPress={() => props.onUpdateTheme({ name: theme.id })}
                          class="items-center gap-2"
                        >
                          <View
                            class={`rounded-full p-[3px] border-[1.5px] transition-colors duration-150 ${
                              active
                                ? "border-foreground"
                                : "border-transparent hover:border-border"
                            }`}
                          >
                            <View
                              class="size-8 rounded-full"
                              style={{
                                backgroundColor: theme.swatch,
                                backgroundImage:
                                  "linear-gradient(180deg, #ffffff33 0%, #ffffff00 58%)",
                                boxShadow: "inset 0 0 0 1px #00000024",
                              }}
                            />
                          </View>

                          <Text
                            class={`text-xs ${
                              active
                                ? "font-semibold text-foreground"
                                : "text-muted-foreground"
                            }`}
                          >
                            {theme.name}
                          </Text>
                        </View>
                      );
                    })}
                  </View>
                </View>

                <Separator />

                <View class="gap-3">
                  <View class="flex-row items-center justify-between">
                    <View class="gap-0.5">
                      <Text class="text-sm font-medium text-foreground">
                        Font Size
                      </Text>
                      <Text class="text-xs text-muted-foreground">
                        Scales chat messages, controls, and icons proportionally.
                      </Text>
                    </View>
                    <View class="flex-row items-center gap-2">
                      {props.state().themeFontSize !== 16 && (
                        <Button
                          variant="ghost"
                          size="xs"
                          onPress={() => props.onUpdateTheme({ fontSize: 16 })}
                        >
                          Reset
                        </Button>
                      )}
                      <Text class="font-mono text-xs tabular-nums text-muted-foreground">
                        {props.state().themeFontSize}px
                      </Text>
                    </View>
                  </View>

                  <Slider
                    accessibilityLabel="Font size"
                    min={12}
                    max={20}
                    step={1}
                    value={props.state().themeFontSize}
                    onChange={({ value }) =>
                      props.onUpdateTheme({ fontSize: Math.round(value as number) })
                    }
                  />

                  <View class="flex-row items-center justify-between">
                    <Text class="text-xs text-muted-foreground">12px</Text>
                    <Text class="text-xs text-muted-foreground">16px (Default)</Text>
                    <Text class="text-xs text-muted-foreground">20px</Text>
                  </View>
                </View>

                <Separator />

                <View class="flex-row gap-8 flex-wrap">
                  <View class="gap-3">
                    <View class="flex-row items-center justify-between gap-4">
                      <Text class="text-sm font-medium text-foreground">
                        Density
                      </Text>
                      <Text class="text-xs text-muted-foreground">
                        {activeDensityLabel()}
                      </Text>
                    </View>

                    <View
                      class="flex-row gap-3"
                      role="radiogroup"
                      accessibilityLabel="Density"
                    >
                      {DENSITY_OPTIONS.map((opt) => {
                        const active = props.state().themeDensity === opt.id;

                        return (
                          <View
                            role="radio"
                            accessibilityLabel={opt.label}
                            accessibilityState={{ checked: active }}
                            onPress={() => props.onUpdateTheme({ density: opt.id })}
                            class="items-center gap-2"
                          >
                            <View
                              class={`p-[3px] border-[1.5px] rounded-xl transition-colors duration-150 ${
                                active
                                  ? "border-foreground"
                                  : "border-transparent hover:border-border"
                              }`}
                            >
                              <View
                                class="w-[72px] h-10 rounded-lg bg-card border border-border px-2.5 justify-center"
                                style={{ gap: opt.gap }}
                              >
                                <View
                                  class="w-full rounded-full bg-primary"
                                  style={{ height: opt.barHeight }}
                                />
                                <View
                                  class="w-3/4 rounded-full bg-muted-foreground/30"
                                  style={{ height: opt.barHeight }}
                                />
                                <View
                                  class="w-5/6 rounded-full bg-muted-foreground/30"
                                  style={{ height: opt.barHeight }}
                                />
                              </View>
                            </View>

                            <Text
                              class={`text-xs ${
                                active
                                  ? "font-semibold text-foreground"
                                  : "text-muted-foreground"
                              }`}
                            >
                              {opt.label}
                            </Text>
                          </View>
                        );
                      })}
                    </View>
                  </View>

                  <View class="gap-3">
                    <View class="flex-row items-center justify-between gap-4">
                      <Text class="text-sm font-medium text-foreground">
                        Corner Radius
                      </Text>
                      <Text class="text-xs text-muted-foreground">
                        {activeRadiusLabel()}
                      </Text>
                    </View>

                    <View
                      class="flex-row gap-3"
                      role="radiogroup"
                      accessibilityLabel="Corner radius"
                    >
                      {RADIUS_OPTIONS.map((opt) => {
                        const active = props.state().themeRadius === opt.id;

                        return (
                          <View
                            role="radio"
                            accessibilityLabel={opt.label}
                            accessibilityState={{ checked: active }}
                            onPress={() => props.onUpdateTheme({ radius: opt.id })}
                            class="items-center gap-2"
                          >
                            <View
                              class={`p-[3px] border-[1.5px] transition-colors duration-150 ${
                                active
                                  ? "border-foreground"
                                  : "border-transparent hover:border-border"
                              }`}
                              style={{ borderRadius: opt.cornerRadius + 4 }}
                            >
                              <View
                                class="w-[72px] h-10 bg-card border border-border px-2.5 justify-center gap-1.5"
                                style={{ borderRadius: opt.cornerRadius }}
                              >
                                <View
                                  class="h-2 w-full bg-primary"
                                  style={{ borderRadius: opt.barRadius }}
                                />
                                <View
                                  class="h-1.5 w-2/3 bg-muted-foreground/30"
                                  style={{ borderRadius: opt.barRadius }}
                                />
                              </View>
                            </View>

                            <Text
                              class={`text-xs ${
                                active
                                  ? "font-semibold text-foreground"
                                  : "text-muted-foreground"
                              }`}
                            >
                              {opt.label}
                            </Text>
                          </View>
                        );
                      })}
                    </View>
                  </View>
                </View>

                <Separator />

                <View class="gap-2.5">
                  <Text class="text-xs font-medium uppercase tracking-wider text-muted-foreground">
                    Preview
                  </Text>

                  <Card>
                    <CardContent class="p-4 gap-3.5">
                      <View class="flex-row items-start gap-3">
                        <Avatar size="sm" name="Coder" fallbackClass="bg-primary/15 text-primary">
                          <AvatarBadge class="bg-primary" />
                        </Avatar>

                        <View class="flex-1 min-w-0 gap-1">
                          <View class="flex-row items-center gap-1.5">
                            <Text class="text-sm font-semibold text-foreground">Coder</Text>
                            <View class="flex-row items-center gap-1 rounded-full bg-primary/12 border border-primary/25 px-1.5 py-0.5">
                              <ShellIcon name="sparkles" size={10} class="tint-primary" />
                              <Text class="text-xs font-medium text-primary leading-none">
                                Agent
                              </Text>
                            </View>
                            <Text class="text-xs text-muted-foreground">Just now</Text>
                          </View>

                          <Text class="text-base text-foreground/95">
                            Updated the theme tokens and verified contrast across every surface.
                          </Text>

                          <View class="flex-row items-center gap-1.5 pt-1">
                            <Badge variant="secondary">✨ 3</Badge>
                            <Badge variant="outline">🚀 2</Badge>
                          </View>
                        </View>
                      </View>

                      <View class="flex-row items-center gap-2 pt-2 border-t border-border/60">
                        <Input
                          value=""
                          readonly
                          size="sm"
                          placeholder="Message #engineering"
                          accessibilityLabel="Theme preview input"
                          class="flex-1"
                        />
                        <Button size="sm">Send</Button>
                      </View>
                    </CardContent>
                  </Card>
                </View>
              </View>
            ) : (
              <View class="p-6 gap-5 terminal:p-2 terminal:gap-2">
                <View class="gap-1">
                  <Text class="text-base font-semibold text-foreground">
                    Account
                  </Text>
                  <Text class="text-xs text-muted-foreground">
                    Active workspace profile and signed-in identity.
                  </Text>
                </View>

                {props.state().currentUser ? (
                  <Card>
                    <CardContent class="p-5 gap-5">
                      <View class="flex-row items-center gap-3.5">
                        <Avatar
                          src={props.state().currentUser!.photoUrl}
                          name={props.state().currentUser!.displayName}
                          size="lg"
                        >
                          <AvatarBadge class="bg-primary" />
                        </Avatar>
                        <View class="flex-1 min-w-0 gap-0.5">
                          <Text class="text-base font-semibold text-foreground truncate">
                            {props.state().currentUser!.displayName}
                          </Text>
                          {props.state().currentUser!.email && (
                            <Text class="text-sm text-muted-foreground truncate">
                              {props.state().currentUser!.email}
                            </Text>
                          )}
                        </View>
                        <Badge variant="secondary">Signed in</Badge>
                      </View>

                      {currentProfile() && (
                        <>
                          <Separator />
                          <DescriptionList>
                            <DescriptionItem>
                              <DescriptionTerm>Workspace</DescriptionTerm>
                              <DescriptionDetails>
                                {currentProfile()!.label}
                              </DescriptionDetails>
                            </DescriptionItem>
                            {!props.state().fixedServer && (
                              <DescriptionItem>
                                <DescriptionTerm>Server</DescriptionTerm>
                                <DescriptionDetails>
                                  {currentProfile()!.server}
                                </DescriptionDetails>
                              </DescriptionItem>
                            )}
                          </DescriptionList>
                        </>
                      )}
                    </CardContent>
                  </Card>
                ) : (
                  <Text class="text-sm text-muted-foreground">Not signed in.</Text>
                )}
              </View>
            )}
          </ScrollArea>
        </View>
      </DialogContent>
    </Dialog>
  );
}
