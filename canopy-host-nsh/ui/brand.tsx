import { Image, View } from "nsh";

// Vector mark matching deploy/macos/AppIcon.png (folded canopy roof over isometric workspace layout).
const CANOPY_ICON_SVG = `<svg xmlns="http://www.w3.org/2000/svg" width="128" height="128" viewBox="0 0 128 128" fill="none">
  <rect width="128" height="128" rx="28" fill="#0A1914"/>
  <polygon points="64,27 65,27.67 65,47.67 64,47 22,75 22,55" fill="#34D399"/>
  <polygon points="64,27 106,55 106,75 64,47" fill="#059669"/>
  <polygon points="64,61 94,81 86.8,85.8 56.8,65.8" fill="#8FB8A8"/>
  <polygon points="52.9,68.4 63.1,75.2 44.2,87.8 34,81" fill="#34D399"/>
  <polygon points="67,77.8 82.9,88.4 64,101 48.1,90.4" fill="#EEF7F3"/>
</svg>`;

const CANOPY_HERO_ART_SVG = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 420 420" width="420" height="420" fill="none">
  <defs>
    <radialGradient id="glow" cx="50%" cy="46%" r="52%">
      <stop offset="0%" stop-color="#34D399" stop-opacity="0.18"/>
      <stop offset="60%" stop-color="#059669" stop-opacity="0.06"/>
      <stop offset="100%" stop-color="#061B1F" stop-opacity="0"/>
    </radialGradient>
  </defs>
  <circle cx="210" cy="210" r="196" fill="url(#glow)"/>
  <polygon points="210,88 212,89.3 212,155.3 210,154 72,246 72,180" fill="#34D399" fill-opacity="0.14"/>
  <polygon points="210,88 348,180 348,246 210,154" fill="#059669" fill-opacity="0.10"/>
  <polygon points="210,200 308,266 284,282 186,216" fill="#A7F3D0" fill-opacity="0.09"/>
  <polygon points="173,224 207,247 145,288 111,266" fill="#34D399" fill-opacity="0.11"/>
  <polygon points="220,255 272,290 210,332 158,297" fill="#EEF7F3" fill-opacity="0.09"/>
</svg>`;

export const CANOPY_ICON_DATA_URI = `data:image/svg+xml,${encodeURIComponent(CANOPY_ICON_SVG)}`;
export const CANOPY_HERO_ART_DATA_URI = `data:image/svg+xml,${encodeURIComponent(CANOPY_HERO_ART_SVG)}`;

export function CanopyBrandMark(props: { size?: number; class?: string }) {
  const size = props.size ?? 40;

  return (
    <View
      class={`shrink-0 overflow-hidden ${props.class ?? ""}`}
      style={{
        width: size,
        height: size,
        borderRadius: Math.round(size * 0.22),
        boxShadow: "0 8px 24px #00000038",
      }}
    >
      <Image
        src={CANOPY_ICON_DATA_URI}
        style={{ width: size, height: size }}
        accessibilityLabel="Canopy"
      />
    </View>
  );
}
