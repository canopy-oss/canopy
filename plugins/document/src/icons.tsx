import { Image } from "nsh";

function lucideSvg(body: string): string {
  const svg =
    `<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" ` +
    `fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">` +
    `${body}</svg>`;

  return `data:image/svg+xml,${encodeURIComponent(svg)}`;
}

export const DOC_ICONS = {
  messageSquare: lucideSvg(
    `<path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"/>`,
  ),
  messageSquarePlus: lucideSvg(
    `<path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"/>` +
      `<path d="M12 7v6"/><path d="M9 10h6"/>`,
  ),
  sparkles: lucideSvg(
    `<path d="M9.937 15.5A2 2 0 0 0 8.5 14.063l-6.135-1.582a.5.5 0 0 1 0-.962L8.5 9.936A2 2 0 0 0 9.937 8.5l1.582-6.135a.5.5 0 0 1 .963 0L14.063 8.5A2 2 0 0 0 15.5 9.937l6.135 1.581a.5.5 0 0 1 0 .964L15.5 14.063a2 2 0 0 0-1.437 1.437l-1.582 6.135a.5.5 0 0 1-.963 0z"/>`,
  ),
  checkCircle: lucideSvg(
    `<circle cx="12" cy="12" r="10"/><path d="m9 12 2 2 4-4"/>`,
  ),
  rotateCcw: lucideSvg(
    `<path d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"/><path d="M3 3v5h5"/>`,
  ),
  pencil: lucideSvg(
    `<path d="M21.174 6.812a1 1 0 0 0-3.986-3.987L3.842 16.174a2 2 0 0 0-.5.83l-1.321 4.352a.5.5 0 0 0 .623.622l4.353-1.32a2 2 0 0 0 .83-.497z"/>` +
      `<path d="m15 5 4 4"/>`,
  ),
  trash2: lucideSvg(
    `<path d="M3 6h18"/><path d="M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6"/>` +
      `<path d="M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2"/>` +
      `<line x1="10" x2="10" y1="11" y2="17"/><line x1="14" x2="14" y1="11" y2="17"/>`,
  ),
  sendHorizontal: lucideSvg(
    `<path d="M3.714 3.048a.498.498 0 0 0-.683.627l2.843 7.627a2 2 0 0 1 0 1.396l-2.842 7.627a.498.498 0 0 0 .682.627l18-8.5a.5.5 0 0 0 0-.904z"/>` +
      `<path d="M6 12h16"/>`,
  ),
} as const;

export type DocIconName = keyof typeof DOC_ICONS;

export function DocIcon(props: { name: DocIconName; size?: number; class?: string }) {
  const size = props.size ?? 14;

  return (
    <Image
      src={DOC_ICONS[props.name]}
      class={`shrink-0 ${props.class ?? "tint-muted-foreground"}`}
      style={{ width: size, height: size }}
      accessibilityLabel=""
    />
  );
}
