import { spawn, type ChildProcess } from "node:child_process";
import net from "node:net";
import path from "node:path";
import readline from "node:readline";
import { fileURLToPath } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
export const REPO_ROOT = path.resolve(HERE, "../../..");

export interface FullStackInfo {
  mode: "full";
  profile: string;
  serverUrl: string;
  secondaryServerUrl: string;
  oidcIssuerUrl: string;
  acpEndpointUrl: string;
  agentId: string;
  agentName: string;
  adminToken: string;
  rootInstanceId: string;
  passkeySetupUrl: string;
}

export interface ZeroconfStackInfo {
  mode: "zeroconf";
  serverUrl: string;
  passkeySetupUrl: string;
}

export interface RunningStack<T> {
  info: T;
  stop: () => Promise<void>;
}

function resolveBin(envName: string, binName: string): string {
  if (process.env[envName]) {
    return process.env[envName]!;
  }

  return path.join(REPO_ROOT, "target", "debug", binName);
}

export async function startE2eStack(mode: "full"): Promise<RunningStack<FullStackInfo>>;
export async function startE2eStack(mode: "zeroconf"): Promise<RunningStack<ZeroconfStackInfo>>;
export async function startE2eStack(
  mode: "full" | "zeroconf",
): Promise<RunningStack<FullStackInfo | ZeroconfStackInfo>> {
  const bin = resolveBin("CANOPY_E2E_STACK_BIN", "e2e-stack");
  const args = ["--mode", mode];

  if (mode === "full" && process.env.CANOPY_E2E_PROFILE) {
    args.push("--profile", process.env.CANOPY_E2E_PROFILE);
  }

  const child = spawn(bin, args, {
    cwd: REPO_ROOT,
    env: { ...process.env },
    stdio: ["ignore", "pipe", "pipe"],
  });

  const stderrChunks: string[] = [];
  child.stderr.on("data", (chunk) => stderrChunks.push(chunk.toString()));

  const info = await new Promise<FullStackInfo | ZeroconfStackInfo>((resolve, reject) => {
    const rl = readline.createInterface({ input: child.stdout });
    const timer = setTimeout(() => {
      rl.close();
      child.kill("SIGTERM");
      reject(
        new Error(
          `Timed out waiting for e2e-stack (${mode}) startup.\nstderr:\n${stderrChunks.join("")}`,
        ),
      );
    }, 90_000);

    rl.on("line", (line) => {
      const trimmed = line.trim();

      if (!trimmed.startsWith("{")) {
        return;
      }

      try {
        const parsed = JSON.parse(trimmed) as FullStackInfo | ZeroconfStackInfo;
        clearTimeout(timer);
        rl.close();
        resolve(parsed);
      } catch {
        // Ignore non-JSON log lines.
      }
    });

    child.once("exit", (code) => {
      clearTimeout(timer);
      rl.close();
      reject(
        new Error(
          `e2e-stack exited early with code ${code}.\nstderr:\n${stderrChunks.join("")}`,
        ),
      );
    });
  });

  return {
    info,
    stop: () => stopProcess(child),
  };
}

export async function startPluginDevWorkbench(
  pluginRelPath: string,
): Promise<{ baseUrl: string; stop: () => Promise<void> }> {
  const port = await allocateEphemeralPort();
  const bin = resolveBin("CANOPY_BIN", "canopy");
  const pluginDir = path.join(REPO_ROOT, pluginRelPath);
  const sdkDir = path.join(REPO_ROOT, "canopy-plugin");

  const child = spawn(
    bin,
    [
      "plugin",
      "dev",
      pluginDir,
      "--port",
      String(port),
      "--plugin-sdk",
      sdkDir,
    ],
    {
      cwd: REPO_ROOT,
      env: { ...process.env },
      stdio: ["ignore", "pipe", "pipe"],
    },
  );

  const stderrChunks: string[] = [];
  child.stderr.on("data", (chunk) => stderrChunks.push(chunk.toString()));

  const baseUrl = `http://127.0.0.1:${port}`;
  const deadline = Date.now() + 20_000;

  while (Date.now() < deadline) {
    if (child.exitCode !== null) {
      throw new Error(
        `canopy plugin dev exited early (${child.exitCode}):\n${stderrChunks.join("")}`,
      );
    }

    try {
      const res = await fetch(`${baseUrl}/__dev/status`);

      if (res.ok) {
        return { baseUrl, stop: () => stopProcess(child) };
      }
    } catch {
      // Retry until ready.
    }

    await new Promise((r) => setTimeout(r, 100));
  }

  await stopProcess(child);
  throw new Error(
    `Timed out waiting for canopy plugin dev at ${baseUrl}.\nstderr:\n${stderrChunks.join("")}`,
  );
}

async function allocateEphemeralPort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const server = net.createServer();
    server.unref();
    server.on("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const addr = server.address();

      if (addr && typeof addr === "object") {
        const { port } = addr;
        server.close(() => resolve(port));
      } else {
        server.close(() => reject(new Error("failed to allocate ephemeral port")));
      }
    });
  });
}

async function stopProcess(child: ChildProcess): Promise<void> {
  if (child.exitCode !== null || child.killed) {
    return;
  }

  child.kill("SIGTERM");

  await new Promise<void>((resolve) => {
    const timer = setTimeout(() => {
      child.kill("SIGKILL");
      resolve();
    }, 5_000);

    child.once("exit", () => {
      clearTimeout(timer);
      resolve();
    });
  });
}
