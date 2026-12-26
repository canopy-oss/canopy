import { Image } from "nsh";

function lucideSvg(body: string): string {
  const svg =
    `<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" ` +
    `fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">` +
    `${body}</svg>`;

  return `data:image/svg+xml,${encodeURIComponent(svg)}`;
}

export const CHAT_ICONS = {
  smile: lucideSvg(
    `<circle cx="12" cy="12" r="10"/><path d="M8 14s1.5 2 4 2 4-2 4-2"/>` +
      `<line x1="9" x2="9.01" y1="9" y2="9"/><line x1="15" x2="15.01" y1="9" y2="9"/>`,
  ),
  smilePlus: lucideSvg(
    `<path d="M22 11v1a10 10 0 1 1-9-10"/><path d="M8 14s1.5 2 4 2 4-2 4-2"/>` +
      `<line x1="9" x2="9.01" y1="9" y2="9"/><line x1="15" x2="15.01" y1="9" y2="9"/>` +
      `<path d="M16 5h6"/><path d="M19 2v6"/>`,
  ),
  messageSquare: lucideSvg(
    `<path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"/>`,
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
  atSign: lucideSvg(
    `<circle cx="12" cy="12" r="4"/><path d="M16 8v5a3 3 0 0 0 6 0v-1a10 10 0 1 0-4 8"/>`,
  ),
  sparkles: lucideSvg(
    `<path d="M9.937 15.5A2 2 0 0 0 8.5 14.063l-6.135-1.582a.5.5 0 0 1 0-.962L8.5 9.936A2 2 0 0 0 9.937 8.5l1.582-6.135a.5.5 0 0 1 .963 0L14.063 8.5A2 2 0 0 0 15.5 9.937l6.135 1.581a.5.5 0 0 1 0 .964L15.5 14.063a2 2 0 0 0-1.437 1.437l-1.582 6.135a.5.5 0 0 1-.963 0z"/>`,
  ),
  chevronRight: lucideSvg(`<path d="m9 18 6-6-6-6"/>`),
  plus: lucideSvg(`<path d="M5 12h14"/><path d="M12 5v14"/>`),
  blocks: lucideSvg(
    `<rect width="7" height="7" x="14" y="3" rx="1"/>` +
      `<path d="M10 21V8a1 1 0 0 0-1-1H4a1 1 0 0 0-1 1v12a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-5a1 1 0 0 0-1-1H3"/>`,
  ),
  maximize2: lucideSvg(
    `<polyline points="15 3 21 3 21 9"/><polyline points="9 21 3 21 3 15"/>` +
      `<line x1="21" x2="14" y1="3" y2="10"/><line x1="3" x2="10" y1="21" y2="14"/>`,
  ),
} as const;

export type ChatIconName = keyof typeof CHAT_ICONS;

export function ChatIcon(props: {
  name: ChatIconName;
  size?: number;
  class?: string;
}) {
  const size = props.size ?? 14;

  return (
    <Image
      src={CHAT_ICONS[props.name]}
      class={`shrink-0 ${props.class ?? "tint-muted-foreground"}`}
      style={{ width: size, height: size }}
      accessibilityLabel=""
    />
  );
}
