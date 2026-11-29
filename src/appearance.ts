export const themes = ["System", "Deep Sea", "Daylight"] as const;
export const fonts = ["Menlo", "Monaco", "Courier New", "JetBrains Mono"] as const;

export interface Appearance {
  theme: typeof themes[number];
  font: typeof fonts[number];
  size: number;
  spacing: number;
}

export const defaultAppearance: Appearance = { theme: "System", font: "Menlo", size: 13, spacing: 1.65 };
const storageKey = "openseelion.appearance";

export function readAppearance(): Appearance {
  try {
    const saved = JSON.parse(localStorage.getItem(storageKey) ?? "null") as Appearance | null;
    if (saved && themes.includes(saved.theme) && fonts.includes(saved.font) &&
        saved.size >= 9 && saved.size <= 36 && saved.spacing >= 1 && saved.spacing <= 2.5) return saved;
  } catch { /* Defaults are used when local preferences are unreadable. */ }
  return defaultAppearance;
}

export function saveAppearance(value: Appearance) {
  localStorage.setItem(storageKey, JSON.stringify(value));
}
