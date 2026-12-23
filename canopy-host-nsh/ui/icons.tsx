import { Image } from "nsh";

function lucideSvg(body: string): string {
  const svg =
    `<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" ` +
    `fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">` +
    `${body}</svg>`;

  return `data:image/svg+xml,${encodeURIComponent(svg)}`;
}

export const SHELL_ICONS = {
  sun: lucideSvg(
    `<circle cx="12" cy="12" r="4"/><path d="M12 2v2"/><path d="M12 20v2"/>` +
      `<path d="m4.93 4.93 1.41 1.41"/><path d="m17.66 17.66 1.41 1.41"/>` +
      `<path d="M2 12h2"/><path d="M20 12h2"/><path d="m6.34 17.66-1.41 1.41"/>` +
      `<path d="m19.07 4.93-1.41 1.41"/>`,
  ),
  moon: lucideSvg(`<path d="M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z"/>`),
  monitor: lucideSvg(
    `<rect width="20" height="14" x="2" y="3" rx="2"/><line x1="8" x2="16" y1="21" y2="21"/>` +
      `<line x1="12" x2="12" y1="17" y2="21"/>`,
  ),
  palette: lucideSvg(
    `<circle cx="13.5" cy="6.5" r=".5" fill="black"/><circle cx="17.5" cy="10.5" r=".5" fill="black"/>` +
      `<circle cx="8.5" cy="7.5" r=".5" fill="black"/><circle cx="6.5" cy="12.5" r=".5" fill="black"/>` +
      `<path d="M12 2C6.5 2 2 6.5 2 12s4.5 10 10 10c.926 0 1.648-.746 1.648-1.688 0-.437-.18-.835-.437-1.125-.29-.289-.438-.652-.438-1.125a1.64 1.64 0 0 1 1.668-1.668h1.996c3.051 0 5.555-2.503 5.555-5.554C21.965 6.012 17.461 2 12 2z"/>`,
  ),
  user: lucideSvg(
    `<path d="M19 21v-2a4 4 0 0 0-4-4H9a4 4 0 0 0-4 4v2"/><circle cx="12" cy="7" r="4"/>`,
  ),
  sparkles: lucideSvg(
    `<path d="M9.937 15.5A2 2 0 0 0 8.5 14.063l-6.135-1.582a.5.5 0 0 1 0-.962L8.5 9.936A2 2 0 0 0 9.937 8.5l1.582-6.135a.5.5 0 0 1 .963 0L14.063 8.5A2 2 0 0 0 15.5 9.937l6.135 1.581a.5.5 0 0 1 0 .964L15.5 14.063a2 2 0 0 0-1.437 1.437l-1.582 6.135a.5.5 0 0 1-.963 0z"/>`,
  ),
} as const;

export type ShellIconName = keyof typeof SHELL_ICONS;

export function ShellIcon(props: {
  name: ShellIconName;
  size?: number;
  class?: string;
}) {
  const size = props.size ?? 15;

  return (
    <Image
      src={SHELL_ICONS[props.name]}
      class={`shrink-0 ${props.class ?? "tint-muted-foreground"}`}
      style={{ width: size, height: size }}
      accessibilityLabel=""
    />
  );
}
