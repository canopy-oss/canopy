import { Text, View } from "nsh";
import {
  Avatar,
  Button,
  DropdownMenu,
  DropdownMenuItem,
  DropdownMenuSeparator,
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
  return (
    <View class="w-16 bg-card border-r border-border py-3 items-center justify-between">
      <View class="w-full items-center gap-2.5">
        {props.state().profiles.map((profile) => {
          const isSelected = props.state().selectedProfile === profile.name;
          const needsAuth = profile.status === "signed-out";
          const fixedServer = props.state().fixedServer;
          const tooltip = fixedServer
            ? profile.label
            : `${profile.label} (${profile.server})`;

          return (
            <View class="w-full relative items-center justify-center">
              {isSelected && (
                <View class="absolute left-0 w-1 h-5 rounded-r-full bg-primary" />
              )}

              <View class="relative">
                <Button
                  size="sm"
                  variant={isSelected ? "default" : "secondary"}
                  selected={isSelected}
                  class="w-10 h-10 rounded-xl px-0"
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
                    <Text class="text-xs font-bold text-destructive-foreground">!</Text>
                  </View>
                )}
              </View>
            </View>
          );
        })}

        {(() => {
          const isAdding = props.state().selectedProfile === null;

          return (
            <View class="w-full relative items-center justify-center">
              {isAdding && (
                <View class="absolute left-0 w-1 h-5 rounded-r-full bg-primary" />
              )}

              <Button
                size="sm"
                variant={isAdding ? "default" : "outline"}
                selected={isAdding}
                iconOnly
                icon="plus"
                class="w-10 h-10 rounded-xl px-0"
                tooltip="Add profile"
                accessibilityLabel="Add profile"
                onPress={props.onAdd}
              />
            </View>
          );
        })()}
      </View>

      <View class="w-full items-center gap-2.5">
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
                  class="w-10 h-10 rounded-full p-0"
                  tooltip={user.displayName}
                  accessibilityLabel={`Account menu for ${user.displayName}`}
                >
                  <Avatar
                    src={user.photoUrl}
                    name={user.displayName}
                    size="lg"
                    accessibilityLabel=""
                  />
                </Button>
              }
            >
              <View class="px-2 py-1.5 gap-0.5">
                <Text class="text-sm font-medium text-foreground">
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
