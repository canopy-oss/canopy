import {
  horizontalSizeClass,
  Image,
  type JSX,
  platform,
  signal,
  Text,
  View,
} from "nsh";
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
} from "nsh-longbridge";
import { CANOPY_HERO_ART_DATA_URI, CanopyBrandMark } from "../brand";
import type { ProfileSummary } from "../types";

function AuthBackdropShell(props: {
  title: string;
  description: string;
  children?: JSX.Element;
}) {
  if (platform.idiom === "terminal") {
    return (
      <View class="flex-1 items-center justify-center p-6">
        <Card class="w-96">
          <CardHeader>
            <CardTitle>{props.title}</CardTitle>
            <CardDescription>{props.description}</CardDescription>
          </CardHeader>
          {props.children}
        </Card>
      </View>
    );
  }

  const isCompact = () => horizontalSizeClass() === "compact";

  return (
    <View
      class={`flex-1 items-center justify-center relative overflow-hidden ${isCompact() ? "p-5" : "p-8"}`}
      style={{
        backgroundColor: "#0a2a2a",
        backgroundImage:
          "linear-gradient(155deg, #1d6159 0%, #0d3a39 48%, #061b1f 100%)",
      }}
    >
      {/* Ambient layered canopy circles across the full backdrop */}
      <View
        class="absolute"
        style={
          isCompact()
            ? { left: -110, top: -110, opacity: 0.45 }
            : { left: -140, top: -140, opacity: 0.48 }
        }
      >
        <Image
          src={CANOPY_HERO_ART_DATA_URI}
          style={isCompact() ? { width: 300, height: 300 } : { width: 500, height: 500 }}
          accessibilityLabel=""
        />
      </View>

      {!isCompact() && (
        <View
          class="absolute"
          style={{ right: -80, top: -120, opacity: 0.28 }}
        >
          <Image
            src={CANOPY_HERO_ART_DATA_URI}
            style={{ width: 380, height: 380 }}
            accessibilityLabel=""
          />
        </View>
      )}

      {!isCompact() && (
        <View
          class="absolute"
          style={{ left: -70, bottom: -170, opacity: 0.24 }}
        >
          <Image
            src={CANOPY_HERO_ART_DATA_URI}
            style={{ width: 420, height: 420 }}
            accessibilityLabel=""
          />
        </View>
      )}

      <View
        class="absolute"
        style={
          isCompact()
            ? { right: -100, bottom: -100, opacity: 0.65 }
            : { right: -110, bottom: -130, opacity: 0.72 }
        }
      >
        <Image
          src={CANOPY_HERO_ART_DATA_URI}
          style={isCompact() ? { width: 360, height: 360 } : { width: 620, height: 620 }}
          accessibilityLabel=""
        />
      </View>

      {/* Top-left brand lockup */}
      <View
        class="absolute flex-row items-center gap-3 z-10"
        style={isCompact() ? { top: 20, left: 20 } : { top: 28, left: 32 }}
      >
        <CanopyBrandMark size={34} />
        <Text
          class="text-xl font-semibold tracking-tight"
          style={{ color: "#f0fdf4" }}
        >
          Canopy
        </Text>
      </View>

      <View class="w-full max-w-[480px] z-10">
        <Card
          class={
            isCompact()
              ? "w-full rounded-2xl"
              : "w-full rounded-2xl px-2 py-8 gap-7"
          }
          style={{ boxShadow: "0 24px 60px #00000059" }}
        >
          <CardHeader class="gap-2">
            <CardTitle class={isCompact() ? "text-xl" : "text-2xl"}>
              {props.title}
            </CardTitle>
            <CardDescription class="text-sm leading-relaxed">
              {props.description}
            </CardDescription>
          </CardHeader>
          {props.children}
        </Card>
      </View>
    </View>
  );
}

export function ProfileSignInScreen(props: {
  profile: ProfileSummary;
  error?: string | null;
  busy: () => boolean;
  onSignIn: () => void;
}) {
  return (
    <AuthBackdropShell
      title={`Reconnect to ${props.profile.label}`}
      description={`Your session on ${props.profile.server} has expired. Sign in again to pick up where you left off.`}
    >
      <CardContent class="gap-5">
        <View class="rounded-xl border border-border bg-muted/40 p-4 gap-1.5">
          <View class="flex-row items-center gap-2">
            <View class="w-2.5 h-2.5 rounded-full bg-destructive shrink-0" />
            <Text class="text-sm font-medium text-foreground">
              {props.profile.label}
            </Text>
          </View>
          <Text class="text-xs text-muted-foreground">
            {props.profile.server}
          </Text>
        </View>

        {props.error && (
          <Alert variant="destructive" icon="octagon-x">
            <AlertDescription>{props.error}</AlertDescription>
          </Alert>
        )}
      </CardContent>

      <CardFooter>
        <Button
          size="lg"
          class="flex-1"
          loading={props.busy()}
          onPress={props.onSignIn}
        >
          {props.busy() ? "Opening browser..." : "Sign in"}
        </Button>
      </CardFooter>
    </AuthBackdropShell>
  );
}

export function RegistrationScreen(props: {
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
    <AuthBackdropShell
      title="Sign in to a workspace"
      description="Enter your Canopy server address and workspace slug to continue."
    >
      <CardContent class="gap-5">
        <View class="gap-2">
          <Text class="text-sm font-medium text-foreground">Server URL</Text>
          <Input
            size="lg"
            value={serverUrl()}
            onChange={({ value }) => serverUrl.set(value)}
            onSubmit={submit}
            placeholder="https://canopy.example.com"
            accessibilityLabel="Server URL"
          />
        </View>

        <View class="gap-2">
          <Text class="text-sm font-medium text-foreground">Workspace</Text>
          <Input
            size="lg"
            value={tenantSlug()}
            onChange={({ value }) => tenantSlug.set(value)}
            onSubmit={submit}
            placeholder="e.g. default"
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
          size="lg"
          class="flex-1"
          loading={props.busy()}
          disabled={!serverUrl().trim() || !tenantSlug().trim()}
          onPress={submit}
        >
          {props.busy() ? "Opening browser..." : "Continue"}
        </Button>
      </CardFooter>
    </AuthBackdropShell>
  );
}

export function WebLoginScreen(props: {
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
    <AuthBackdropShell
      title="Sign in to a workspace"
      description="Enter a workspace slug to sign in with passkey or SSO."
    >
      <CardContent class="gap-5">
        <View class="gap-2">
          <Text class="text-sm font-medium text-foreground">Workspace</Text>
          <Input
            size="lg"
            value={tenantSlug()}
            onChange={({ value }) => tenantSlug.set(value)}
            onSubmit={submit}
            placeholder="e.g. default"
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
          size="lg"
          class="flex-1"
          loading={props.busy()}
          disabled={!tenantSlug().trim()}
          onPress={submit}
        >
          {props.busy() ? "Continuing..." : "Continue"}
        </Button>
      </CardFooter>
    </AuthBackdropShell>
  );
}
