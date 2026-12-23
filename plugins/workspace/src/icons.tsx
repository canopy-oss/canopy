import { Image } from "nsh";

function lucideSvg(body: string): string {
  const svg =
    `<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" ` +
    `fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">` +
    `${body}</svg>`;

  return `data:image/svg+xml,${encodeURIComponent(svg)}`;
}

export const LUCIDE_ICONS = {
  hash: lucideSvg(
    `<line x1="4" x2="20" y1="9" y2="9"/><line x1="4" x2="20" y1="15" y2="15"/>` +
      `<line x1="10" x2="8" y1="3" y2="21"/><line x1="16" x2="14" y1="3" y2="21"/>`,
  ),
  messageSquare: lucideSvg(
    `<path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"/>`,
  ),
  checkSquare: lucideSvg(
    `<path d="m9 11 3 3L22 4"/><path d="M21 12v7a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h11"/>`,
  ),
  layoutGrid: lucideSvg(
    `<rect width="7" height="7" x="3" y="3" rx="1"/><rect width="7" height="7" x="14" y="3" rx="1"/>` +
      `<rect width="7" height="7" x="14" y="14" rx="1"/><rect width="7" height="7" x="3" y="14" rx="1"/>`,
  ),
  folder: lucideSvg(
    `<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>`,
  ),
  squarePen: lucideSvg(
    `<path d="M12 3H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-7"/>` +
      `<path d="M18.375 2.625a1 1 0 0 1 3 3l-9.013 9.014a2 2 0 0 1-.853.505l-2.873.84a.5.5 0 0 1-.62-.62l.84-2.873a2 2 0 0 1 .506-.852z"/>`,
  ),
} as const;

export type LucideIconName = keyof typeof LUCIDE_ICONS;

export function LucideIcon(props: {
  name: LucideIconName;
  size?: number;
  class?: string;
}) {
  const size = props.size ?? 15;

  return (
    <Image
      src={LUCIDE_ICONS[props.name]}
      class={`shrink-0 ${props.class ?? "tint-muted-foreground"}`}
      style={{ width: size, height: size }}
      accessibilityLabel=""
    />
  );
}
