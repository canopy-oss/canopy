import { platform, Text, View } from "nsh";
import {
  Avatar,
  AvatarBadge,
  Button,
  DropdownMenu,
  DropdownMenuItem,
  DropdownMenuSeparator,
  Separator,
} from "nsh-longbridge";
import type { ProfileSummary, ShellState } from "../types";

function tenantInitials(profile: ProfileSummary): string {
  const source = (profile.label || profile.name).trim();
  const parts = source.split(/[\s\-_]+/).filter(Boolean);

  if (parts.length >= 2) {
    return (parts[0][0] + parts[1][0]).toUpperCase();
  }

  return source.slice(0, 2).toUpperCase() || "?";
}

export function ProfileRail(props: {
  state: () => ShellState;
  busy: () => boolean;
  onSelect: (name: string) => void;
  onAdd: () => void;
  onOpenSettings: () => void;
  onSignOut: () => void;
}) {
  const isTerminal = platform.idiom === "terminal";

  return (
    <View class="w-[60px] bg-muted/45 border-r border-border py-3 items-center justify-between terminal:w-10 terminal:bg-transparent terminal:py-0">
      <View class="w-full items-center gap-2 terminal:gap-0">
        {props.state().profiles.map((profile) => {
          const isSelected = props.state().selectedProfile === profile.name;
          const needsAuth = profile.status === "signed-out";
          const fixedServer = props.state().fixedServer;
          const tooltip = fixedServer
            ? profile.label
            : `${profile.label} (${profile.server})`;

          return (
            <View class="group w-full relative items-center justify-center">
              <View
                class={`absolute left-0 w-[3px] rounded-r-full bg-primary transition-all duration-150 ${
                  isSelected
                    ? "h-6 opacity-100"
                    : "h-2 opacity-0 group-hover:opacity-60"
                }`}
              />

              <View class="relative">
                <Button
                  size="sm"
                  variant={isSelected ? "default" : "secondary"}
                  selected={isSelected}
                  class={`w-10 h-10 px-0 font-semibold transition-all duration-150 ${
                    isSelected ? "rounded-xl" : "rounded-2xl hover:rounded-xl"
                  }`}
                  tooltip={tooltip}
                  accessibilityLabel={
                    isSelected ? `${tooltip} (selected)` : tooltip
                  }
                  onPress={() => props.onSelect(profile.name)}
                >
                  {tenantInitials(profile)}
                </Button>

                {needsAuth && (
                  <View class="absolute -top-0.5 -right-0.5 w-3.5 h-3.5 rounded-full bg-destructive items-center justify-center border border-card">
                    <Text class="text-[10px] font-bold text-destructive-foreground">!</Text>
                  </View>
                )}
              </View>
            </View>
          );
        })}

        {props.state().profiles.length > 0 && (
          <View class="w-7 py-0.5 terminal:w-full terminal:py-0">
            <Separator />
          </View>
        )}

        {(() => {
          const isAdding = props.state().selectedProfile === null;

          return (
            <View class="w-full relative items-center justify-center">
              {isAdding && (
                <View class="absolute left-0 w-[3px] h-6 rounded-r-full bg-primary" />
              )}

              <Button
                size="sm"
                variant={isAdding ? "default" : "ghost"}
                selected={isAdding}
                iconOnly={!isTerminal}
                icon={isTerminal ? undefined : "plus"}
                class={`w-10 h-10 px-0 border border-dashed border-border transition-all duration-150 terminal:w-auto terminal:h-auto terminal:border-0 ${
                  isAdding
                    ? "rounded-xl border-solid border-primary"
                    : "rounded-2xl hover:rounded-xl hover:border-foreground/30 text-muted-foreground hover:text-foreground"
                }`}
                tooltip="Add workspace"
                accessibilityLabel="Add workspace"
                onPress={props.onAdd}
              >
                {isTerminal ? <Text>+</Text> : undefined}
              </Button>
            </View>
          );
        })()}
      </View>

      <View class="w-full items-center gap-2.5 terminal:gap-0">
        {(() => {
          const user = props.state().currentUser;

          if (!user) {
            return null;
          }

          return (
            <DropdownMenu
              placement="right"
              align="end"
              contentClass="w-56"
              trigger={
                <Button
                  size="lg"
                  variant="ghost"
                  iconOnly
                  class="w-10 h-10 rounded-full p-0 hover:bg-transparent"
                  tooltip={user.displayName}
                  accessibilityLabel={`Account menu for ${user.displayName}`}
                >
                  <Avatar
                    src={user.photoUrl}
                    name={user.displayName}
                    size="md"
                    accessibilityLabel=""
                  >
                    <AvatarBadge class="bg-primary" />
                  </Avatar>
                </Button>
              }
            >
              <View class="px-2.5 py-2 gap-0.5">
                <Text class="text-sm font-semibold text-foreground">
                  {user.displayName}
                </Text>
                {user.email && (
                  <Text class="text-xs text-muted-foreground">
                    {user.email}
                  </Text>
                )}
              </View>
              <DropdownMenuSeparator />
              <DropdownMenuItem
                icon="settings"
                onSelect={props.onOpenSettings}
              >
                Settings
              </DropdownMenuItem>
              <DropdownMenuSeparator />
              <DropdownMenuItem
                icon="log-out"
                variant="destructive"
                disabled={props.busy()}
                onSelect={props.onSignOut}
              >
                Sign out
              </DropdownMenuItem>
            </DropdownMenu>
          );
        })()}
      </View>
    </View>
  );
}
