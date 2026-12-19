// Parse exactly one chord. Only these fixed key names or numeric codes reach
// the native keyboard helpers. Literal text takes a separate path.
type Key = [windows: number, mac: number, x11: string];

const special = new Map<string, Key>([
  ["enter", [13, 36, "Return"]], ["escape", [27, 53, "Escape"]],
  ["tab", [9, 48, "Tab"]], ["space", [32, 49, "space"]],
  ["backspace", [8, 51, "BackSpace"]], ["delete", [46, 117, "Delete"]],
  ["left", [37, 123, "Left"]], ["right", [39, 124, "Right"]],
  ["up", [38, 126, "Up"]], ["down", [40, 125, "Down"]],
  ["home", [36, 115, "Home"]], ["end", [35, 119, "End"]],
  ["pageup", [33, 116, "Page_Up"]], ["pagedown", [34, 121, "Page_Down"]],
  ["-", [189, 27, "minus"]], ["=", [187, 24, "equal"]], ["/", [191, 44, "slash"]],
  ["[", [219, 33, "bracketleft"]], ["]", [221, 30, "bracketright"]],
  [".", [190, 47, "period"]], [",", [188, 43, "comma"]],
]);
const macLetters = [0, 11, 8, 2, 14, 3, 5, 4, 34, 38, 40, 37, 46, 45, 31, 35, 12, 15, 1, 17, 32, 9, 13, 7, 16, 6];
const macDigits = [29, 18, 19, 20, 21, 23, 22, 26, 28, 25];
const macFunction = [122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111];
const modifiers = new Map<string, [number, string]>([
  ["ctrl", [17, "ctrl"]], ["shift", [16, "shift"]], ["alt", [18, "alt"]], ["meta", [91, "Super_L"]],
]);
const aliases = new Map(Object.entries({
  control: "ctrl", cmd: "meta", command: "meta", win: "meta", super: "meta", option: "alt",
  return: "enter", esc: "escape", del: "delete", arrowup: "up", arrowdown: "down", arrowleft: "left", arrowright: "right",
}));

function lookup(name: string): Key | undefined {
  if (/^[a-z]$/.test(name)) return [name.toUpperCase().charCodeAt(0), macLetters[name.charCodeAt(0) - 97], name];
  if (/^[0-9]$/.test(name)) return [name.charCodeAt(0), macDigits[Number(name)], name];
  if (/^f([1-9]|1[0-2])$/.test(name)) {
    const n = Number(name.slice(1));
    return [111 + n, macFunction[n - 1], "F" + n];
  }
  return special.get(name);
}

export function chord(value: string | undefined) {
  const parts = (value ?? "").toLowerCase().split("+").map(part => part.trim()).map(part => aliases.get(part) ?? part);
  const key = lookup(parts.pop()!);
  if (!key || new Set(parts).size !== parts.length || parts.some(part => !modifiers.has(part))) {
    throw new Error("Use one key or shortcut like Enter, Ctrl+Shift+A or Cmd+Left");
  }
  return {
    windows: [...parts.map(p => modifiers.get(p)![0]), key[0]],
    // No application detection. A shifted letter is eligible only when the
    // live target layout can round-trip the entire shortcut before dispatch.
    ...(parts.includes("shift") && !parts.includes("meta") && key[0] >= 65 && key[0] <= 90 && { preferScanCodes: true }),
    mac: { code: key[1], modifiers: parts },
    x11: [...parts.map(p => modifiers.get(p)![1]), key[2]].join("+"),
  };
}

export function literal(text: string | undefined, limit = 1024): string {
  const value = text?.replace(/\r\n/g, "\n");
  if (!value || value.length > limit || /[\x00-\x09\x0b-\x1f\x7f-\x9f\uD800-\uDFFF]/u.test(value)) {
    throw new Error(`Use 1–${limit} UTF-16 units of text with LF or CRLF line breaks. Send Tab separately with key.`);
  }
  return value;
}

export function typing(value: string | undefined, typeDelayMs?: number) {
  const text = literal(value);
  if (typeDelayMs !== undefined && (!Number.isInteger(typeDelayMs) || typeDelayMs < 0 || typeDelayMs > 1000)) {
    throw new Error("typeDelayMs must be 0–1000");
  }
  const count = Array.from(text).length;
  // Reserve time to recheck focus around Enter and during paced input.
  const duration = count * 10 + (count - 1) * (typeDelayMs ?? 0) + (text.split("\n").length - 1) * 100;
  if (duration > 18_000) throw new Error("Typing too long. Reduce typeDelayMs or split the text.");
  return { input: { text, typeDelayMs }, duration };
}

// Preflight the entire request before any dispatch. Keep scalar boundaries and
// use the original focus ID for every chunk. Never redispatch an uncertain part.
export function textChunks(value: string, delay?: number) {
  const parts: string[] = [];
  let part = "", budget = 0, total = 0;
  for (const ch of value) {
    const cost = 10 + (delay ?? 0) + (ch === "\n" ? 100 : 0);
    if (part.length + ch.length > 1024 || budget + cost > 18_000) {
      parts.push(part);
      part = "";
      budget = 0;
    }
    part += ch;
    budget += cost;
    total += cost;
  }
  if (total > 180_000) throw new Error("Typing too long. Reduce typeDelayMs or use a direct edit.");
  return [...parts, part].map(text => typing(text, delay).input);
}

export function pointerModifiers(names?: readonly string[]) {
  if (names === undefined) return undefined;
  if (!Array.isArray(names) || !names.length || names.length > 3 || new Set(names).size !== names.length ||
      names.some(n => !["shift", "ctrl", "alt"].includes(n))) throw new Error("Use distinct modifiers: shift, ctrl, alt");
  return names;
}
