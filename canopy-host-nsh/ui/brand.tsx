import { Image, View } from "nsh";

// Vector mark matching deploy/macos/AppIcon.png (layered translucent tree canopy on deep pine-teal).
const CANOPY_ICON_SVG = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 128 128" width="128" height="128">
  <defs>
    <radialGradient id="bg" cx="50%" cy="18%" r="85%">
      <stop offset="0%" stop-color="#1e635a"/>
      <stop offset="52%" stop-color="#0e3c3b"/>
      <stop offset="100%" stop-color="#061d21"/>
    </radialGradient>
    <linearGradient id="domeTop" x1="50%" y1="0%" x2="50%" y2="100%">
      <stop offset="0%" stop-color="#b9e9b8" stop-opacity="0.72"/>
      <stop offset="100%" stop-color="#3c9477" stop-opacity="0.28"/>
    </linearGradient>
    <linearGradient id="domeMid" x1="50%" y1="0%" x2="50%" y2="100%">
      <stop offset="0%" stop-color="#9fe0b1" stop-opacity="0.58"/>
      <stop offset="100%" stop-color="#2c7a64" stop-opacity="0.24"/>
    </linearGradient>
    <linearGradient id="rim" x1="50%" y1="0%" x2="50%" y2="100%">
      <stop offset="0%" stop-color="#f2f9d4" stop-opacity="0.92"/>
      <stop offset="100%" stop-color="#6ee7b7" stop-opacity="0.25"/>
    </linearGradient>
    <linearGradient id="trunk" x1="50%" y1="0%" x2="50%" y2="100%">
      <stop offset="0%" stop-color="#4e442c"/>
      <stop offset="100%" stop-color="#3b3421"/>
    </linearGradient>
  </defs>
  <rect width="128" height="128" rx="28" fill="url(#bg)"/>
  <path d="M58 76 C58 88 57 96 54 103 L74 103 C71 96 70 88 70 76 Z" fill="url(#trunk)"/>
  <ellipse cx="47" cy="70" rx="24" ry="20" fill="url(#domeMid)" stroke="url(#rim)" stroke-width="1.4" transform="rotate(-14 47 70)"/>
  <ellipse cx="81" cy="70" rx="24" ry="20" fill="url(#domeMid)" stroke="url(#rim)" stroke-width="1.4" transform="rotate(14 81 70)"/>
  <ellipse cx="52" cy="56" rx="23" ry="19" fill="url(#domeTop)" stroke="url(#rim)" stroke-width="1.5" transform="rotate(-10 52 56)"/>
  <ellipse cx="76" cy="56" rx="23" ry="19" fill="url(#domeTop)" stroke="url(#rim)" stroke-width="1.5" transform="rotate(10 76 56)"/>
  <ellipse cx="64" cy="46" rx="22" ry="20" fill="url(#domeTop)" stroke="url(#rim)" stroke-width="1.6"/>
  <rect x="1" y="1" width="126" height="126" rx="27" fill="none" stroke="#ffffff" stroke-opacity="0.14" stroke-width="1.5"/>
</svg>`;

const CANOPY_HERO_ART_SVG = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 420 420" width="420" height="420">
  <defs>
    <radialGradient id="glow" cx="50%" cy="42%" r="55%">
      <stop offset="0%" stop-color="#6ee7b7" stop-opacity="0.22"/>
      <stop offset="60%" stop-color="#1b6b5d" stop-opacity="0.08"/>
      <stop offset="100%" stop-color="#061d21" stop-opacity="0"/>
    </radialGradient>
    <linearGradient id="arcFill" x1="50%" y1="0%" x2="50%" y2="100%">
      <stop offset="0%" stop-color="#a7f3d0" stop-opacity="0.20"/>
      <stop offset="100%" stop-color="#1f6f61" stop-opacity="0.04"/>
    </linearGradient>
    <linearGradient id="arcStroke" x1="50%" y1="0%" x2="50%" y2="100%">
      <stop offset="0%" stop-color="#ecfccb" stop-opacity="0.45"/>
      <stop offset="100%" stop-color="#34d399" stop-opacity="0.06"/>
    </linearGradient>
  </defs>
  <circle cx="210" cy="195" r="190" fill="url(#glow)"/>
  <ellipse cx="145" cy="242" rx="92" ry="74" fill="url(#arcFill)" stroke="url(#arcStroke)" stroke-width="1.5" transform="rotate(-14 145 242)"/>
  <ellipse cx="275" cy="242" rx="92" ry="74" fill="url(#arcFill)" stroke="url(#arcStroke)" stroke-width="1.5" transform="rotate(14 275 242)"/>
  <ellipse cx="164" cy="190" rx="88" ry="72" fill="url(#arcFill)" stroke="url(#arcStroke)" stroke-width="1.6" transform="rotate(-10 164 190)"/>
  <ellipse cx="256" cy="190" rx="88" ry="72" fill="url(#arcFill)" stroke="url(#arcStroke)" stroke-width="1.6" transform="rotate(10 256 190)"/>
  <ellipse cx="210" cy="148" rx="84" ry="76" fill="url(#arcFill)" stroke="url(#arcStroke)" stroke-width="1.8"/>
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
