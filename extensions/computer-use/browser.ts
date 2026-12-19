import type { Args } from "./computer.ts";

// Discovery and revalidation use the same bounded, declarative label plan.
// These are exact ARIA roles, never selectors, scripts or permission to click.
export const contentRoles = ["button", "link"] as const;

export const pageSize = { default: 50, max: 200, bytes: 32 * 1024 };

// A read is a scoped query for text fragments and links, never a request
// for a document or for arbitrary attributes. The bridge checks the scope.
export function browserQuery(args: Args) {
  const { limit: size, offset: start, ...filter } = args.control ?? {};
  if ((size !== undefined && args.limit !== undefined) || (start !== undefined && args.offset !== undefined)) {
    throw new Error("Specify limit and offset once, not both on the request and in control");
  }
  const limit = args.limit ?? size ?? pageSize.default;
  const offset = args.offset ?? start ?? 0;
  if (!Number.isInteger(limit) || limit < 1 || limit > pageSize.max || !Number.isSafeInteger(offset) || offset < 0) {
    throw new Error(`Browser limit must be 1–${pageSize.max}; offset must be a nonnegative integer`);
  }
  const page = { limit, offset, contentRoles, ...(args.element && { within: args.element }) };
  if (args.operation === "read") {
    return { ...page, role: "text", roleAlias: "link", chunkText: true };
  }
  if (!Object.keys(filter).length) throw new Error("browser find requires tab and a nonempty control filter");
  if (Object.entries(filter).some(([k, v]) => !["name", "automationId", "role"].includes(k) || typeof v !== "string" || !v.trim())) {
    throw new Error("Browser find requires name, automationId or role; state filters are native only");
  }
  const role = filter.role?.trim().toLowerCase();
  return { ...page, ...filter, ...(role && { role }), previewChars: 512, ...(role === "textbox" && { roleAlias: "searchbox" }) };
}

export function browserResult(data: any, { limit, offset }: ReturnType<typeof browserQuery>, read: boolean) {
  const rows = data?.elements;
  if (!Array.isArray(rows) || rows.length > limit || Buffer.byteLength(JSON.stringify(rows)) > pageSize.bytes ||
      rows.some(row => !row || typeof row.role !== "string") || (data.resultsLimited && !rows.length)) {
    throw new Error("Invalid browser query result");
  }
  // Advance by actual returned rows: the byte budget can fill before limit.
  const page = { truncated: !!(data.truncated || data.scanIncomplete || data.resultsLimited),
    scanIncomplete: !!data.scanIncomplete, resultsLimited: !!data.resultsLimited,
    ...(offset > 0 && { offset }), ...(data.resultsLimited && { nextOffset: offset + rows.length }) };
  if (!read) return { elements: rows, ...page };
  let text = "";
  const links = [];
  for (const row of rows) {
    if (row.role === "text" && !row.tag && typeof row.name === "string") {
      text += (text && !row.continued ? " " : "") + row.name;
    } else if (row.role.split(/\s+/).includes("link") || ["a", "area", "link"].includes(row.tag)) links.push(row);
    else throw new Error("Invalid browser read result");
  }
  return { text, links, ...(rows[0]?.continued && { continued: true }), ...page };
}

// Only these operations may bypass the desktop/input gates. Unknown operations
// are never treated as observations, even if they carry a valid tab ID.
export function isBrowserRead({ action, operation }: Args): boolean {
  return action === "browser" && (operation === "tabs" || operation === "find" || operation === "read");
}

const tabs = 'Use action:"browser", operation:"tabs" for page IDs.';
const dom = 'Get a dom: element and its listed operations from action:"browser", operation:"find" with tab and control.';
const input = 'Use action:"browser" with operation:"click", "focus" or "type" as listed, window (foreground ID from windows), tab and element (dom: reference).';

// Diagnose a wrong namespace before a controls grant, desktop probe or general
// field validation can mask it. Never redirect an operation to another provider.
export function checkBrowserTarget(args: Args): void {
  const { action, operation, window, tab, element } = args;
  if ((action !== "browser" || (operation !== "find" && operation !== "read")) &&
      [args.limit, args.offset, args.control?.limit, args.control?.offset].some(v => v !== undefined)) {
    throw new Error("limit and offset require browser find or read");
  }
  if (action !== "browser") {
    if (element?.startsWith("dom:")) throw new Error(`dom: is a browser element, not a native control. ${input} ${tabs}`);
    if (action === "find" && tab !== undefined) throw new Error('For DOM search use action:"browser", operation:"find" with tab and control. Native find uses window.');
    if (tab !== undefined) throw new Error(`Only action:"browser" accepts tab. ${tabs}`);
    return;
  }
  if (operation === "tabs") return;
  if (operation === "find" || operation === "read") {
    if (!tab) throw new Error(`Browser ${operation} requires tab. ${tabs}`);
    if ((operation === "read" || element !== undefined) && !/^dom:[a-f0-9]{24}$/.test(element ?? "")) {
      throw new Error(`Browser ${operation} requires a dom: container with a listed read operation. ${dom}`);
    }
    return;
  }
  if (operation !== "click" && operation !== "focus" && operation !== "type") {
    throw new Error(`Browser operations: tabs, find, read, click, focus, type. ${element ? input : tabs}`);
  }
  if (element && !element.startsWith("dom:")) throw new Error(`Native references use action:"control" with window. ${dom}`);
  const missing = [!window && "window", !tab && "tab", !element && "element", operation === "type" && !args.text && "text"].filter(Boolean);
  if (missing.length) throw new Error(`Browser ${operation} missing: ${missing.join(", ")}. ${input}${!tab ? ` ${tabs}` : ""}${!element ? ` ${dom}` : ""}`);
  if (!/^dom:[a-f0-9]{24}$/.test(element!)) throw new Error(dom);
}
