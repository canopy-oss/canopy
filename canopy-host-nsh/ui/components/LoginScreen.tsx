import { signal, View } from "nsh";
import {
  Alert,
  AlertDescription,
  Button,
  Card,
  CardContent,
  CardDescription,
  CardFooter,
  CardHeader,
  CardTitle,
  Input,
  Label,
} from "nsh-longbridge";
import type { ProfileSummary } from "../types";

export function ProfileSignInScreen(props: {
  profile: ProfileSummary;
  error?: string | null;
  busy: () => boolean;
  onSignIn: () => void;
}) {
  return (
    <View class="flex-1 items-center justify-center p-6">
      <Card class="w-96">
        <CardHeader>
          <View class="flex-row items-center gap-2.5">
            <View class="w-3 h-3 rounded-full bg-destructive" />
            <CardTitle>{props.profile.label}</CardTitle>
          </View>
          <CardDescription>
            Sign in again to reconnect to {props.profile.server}.
          </CardDescription>
        </CardHeader>

        {props.error && (
          <CardContent>
            <Alert variant="destructive" icon="octagon-x">
              <AlertDescription>{props.error}</AlertDescription>
            </Alert>
          </CardContent>
        )}

        <CardFooter>
          <Button
            class="flex-1"
            loading={props.busy()}
            onPress={props.onSignIn}
          >
            {props.busy() ? "Opening browser..." : "Sign in with SSO"}
          </Button>
        </CardFooter>
      </Card>
    </View>
  );
}

export function RegistrationScreen(props: {
  hasProfiles: boolean;
  error?: string | null;
  busy: () => boolean;
  onSubmit: (server: string, tenantSlug: string) => void;
}) {
  const serverUrl = signal("");
  const tenantSlug = signal("");

  const submit = () => {
    const server = serverUrl().trim();
    const tenant = tenantSlug().trim();

    if (!server || !tenant || props.busy()) {
      return;
    }

    props.onSubmit(server, tenant);
  };

  return (
    <View class="flex-1 items-center justify-center p-6">
      <Card class="w-96">
        <CardHeader>
          <View class="flex-row items-center gap-2.5">
            <View class="w-3 h-3 rounded-full bg-primary" />
            <CardTitle>{props.hasProfiles ? "Add profile" : "Connect to Canopy"}</CardTitle>
          </View>
          <CardDescription>
            Enter your Canopy server URL and tenant to sign in with SSO.
          </CardDescription>
        </CardHeader>

        <CardContent class="gap-4">
          <View class="gap-2">
            <Label>Server URL</Label>
            <Input
              value={serverUrl()}
              onChange={({ value }) => serverUrl.set(value)}
              onSubmit={submit}
              placeholder="https://canopy.example.com"
              accessibilityLabel="Server URL"
            />
          </View>

          <View class="gap-2">
            <Label>Tenant</Label>
            <Input
              value={tenantSlug()}
              onChange={({ value }) => tenantSlug.set(value)}
              onSubmit={submit}
              placeholder="e.g. acme"
              accessibilityLabel="Tenant"
            />
          </View>

          {props.error && (
            <Alert variant="destructive" icon="octagon-x">
              <AlertDescription>{props.error}</AlertDescription>
            </Alert>
          )}
        </CardContent>

        <CardFooter>
          <Button
            class="flex-1"
            loading={props.busy()}
            disabled={!serverUrl().trim() || !tenantSlug().trim()}
            onPress={submit}
          >
            {props.busy() ? "Opening browser..." : "Sign in with SSO"}
          </Button>
        </CardFooter>
      </Card>
    </View>
  );
}

export function WebLoginScreen(props: {
  hasProfiles: boolean;
  error?: string | null;
  busy: () => boolean;
  onSubmit: (tenantSlug: string) => void;
}) {
  const tenantSlug = signal("");

  const submit = () => {
    const slug = tenantSlug().trim();

    if (!slug || props.busy()) {
      return;
    }

    props.onSubmit(slug);
  };

  return (
    <View class="flex-1 items-center justify-center p-6">
      <Card class="w-96">
        <CardHeader>
          <View class="flex-row items-center gap-2.5">
            <View class="w-3 h-3 rounded-full bg-primary" />
            <CardTitle>{props.hasProfiles ? "Add profile" : "Canopy"}</CardTitle>
          </View>
          <CardDescription>
            {props.hasProfiles
              ? "Enter a tenant slug to sign in with SSO."
              : "Sign in with your organization SSO provider to continue."}
          </CardDescription>
        </CardHeader>

        <CardContent class="gap-4">
          <View class="gap-2">
            <Label>Tenant</Label>
            <Input
              value={tenantSlug()}
              onChange={({ value }) => tenantSlug.set(value)}
              onSubmit={submit}
              placeholder="e.g. acme"
              accessibilityLabel="Tenant"
            />
          </View>

          {props.error && (
            <Alert variant="destructive" icon="octagon-x">
              <AlertDescription>{props.error}</AlertDescription>
            </Alert>
          )}
        </CardContent>

        <CardFooter>
          <Button
            class="flex-1"
            loading={props.busy()}
            disabled={!tenantSlug().trim()}
            onPress={submit}
          >
            {props.busy() ? "Redirecting to SSO..." : "Sign in with SSO"}
          </Button>
        </CardFooter>
      </Card>
    </View>
  );
}
