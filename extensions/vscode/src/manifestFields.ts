// Field names follow the tagged compiler's drive_core/workspace/manifest/parse.blood schema.
const linkFields = {
  c_sources: "Package-relative C sources to compile.",
  include_dirs: "Package-relative directories to search for headers.",
  c_flags: "Compiler flags for the native sources.",
  libs: "Libraries to link.",
  lib_dirs: "Package-relative directories to search for libraries.",
  frameworks: "Apple framework names to link.",
  ld_flags: "Native linker flags.",
};

const legacyLinkSections = ["common", "macos", "linux", "windows"];

export const manifestFields: Record<string, Record<string, string>> = {
  Package: {
    name: "Package name used to resolve dependencies and command targets.",
    trust: "Package trust claim, vouched for by the root workspace.",
    version: "Package version in SemVer format.",
    src: "Package-relative source directory.",
    entry: "Default qualified entry function for `blood run`.",
    caps: "Capabilities available to the package. An empty list declares a pure capability ceiling.",
    test_caps: "Additional capabilities available to the package's tests.",
    ffi: "Native source, include, and linker configuration.",
    windows: "Icon and version information for Windows binaries.",
    batches: "Source groups selected by include and exclude path patterns.",
    unloaded: "Paths excluded from source discovery.",
    deps: "Dependencies available to package code.",
    test_deps: "Dependencies available only to package tests.",
    grants: "Root approvals for capabilities requested by transitive dependencies.",
    toolchain: "Blood compiler version for a standalone package, without a leading `v`.",
  },
  Workspace: {
    members: "Workspace member directories or glob patterns.",
    default: "Default subset of workspace member paths.",
    grants: "Root approvals for capabilities requested by transitive dependencies.",
    toolchain: "Blood compiler version for the workspace, without a leading `v`.",
  },
  Dep: {
    name: "Name of the dependency package.",
    source: "Dependency source: `.Workspace`, `.Blood`, `.Path { ... }`, or `.Git { ... }`.",
    caps: "Capabilities this dependency may receive.",
    allow_ffi: "Permit this dependency's native code.",
    allow_callbacks: "Exact exported native callback names this dependency may define.",
  },
  Grant: {
    via: "Dependency path from a direct dependency to the package receiving the grant.",
    source: "Required in Blood 0.0.27. Identifies the approved package as `.Blood` or `.Git { url, path? }`.",
    caps: "Capabilities approved for the transitive dependency.",
    allow_ffi: "Permit native code in this transitive dependency.",
    allow_callbacks: "Exact exported native callback names this transitive dependency may define.",
  },
  "GrantSource.Git": {
    url: "Git repository URL of the approved transitive dependency.",
    path: "Package directory inside the approved Git repository.",
  },
  Git: {
    url: "Git repository URL.",
    rev: "Exact Git commit. Use at most one of `rev`, `tag`, or `branch`.",
    tag: "Git tag. Use at most one of `rev`, `tag`, or `branch`.",
    branch: "Git branch. Use at most one of `rev`, `tag`, or `branch`.",
    version: "Expected package version.",
    hash: "Expected package content hash.",
    path: "Package directory inside the repository.",
  },
  Path: { path: "Dependency directory relative to the declaring package." },
  Batch: {
    name: "Name of this source batch.",
    marks: "Marks that describe how the compiler loads the batch.",
    include: "Path patterns that select files for the batch.",
    exclude: "Path patterns that remove files from the batch.",
  },
  Ffi: {
    symbols: "Native symbols this package can call.",
    archives: "Prebuilt native archives pinned by target and SHA-256 checksum.",
    links: "Native build and link settings in a list of per-target Link records.",
    common: "Native build and link settings shared by all targets.",
    macos: "Additional native build and link settings for macOS.",
    linux: "Additional native build and link settings for Linux.",
    windows: "Additional native build and link settings for Windows.",
  },
  Link: {
    target: "Optional target selector: apple, a lowercase OS name, or a canonical target triple. Omit it to apply to every target.",
    ...linkFields,
  },
  "Ffi.LegacyLink": linkFields,
  Archive: {
    target: "Canonical Blood target name for this native archive.",
    url: "HTTPS URL for the archive, ending in `.tar.gz` or `.zip`.",
    sha256: "Expected SHA-256 checksum as 64 lowercase hexadecimal digits.",
  },
  Windows: {
    icon: "Package-relative icon file for the Windows binary.",
    product: "Product name in Windows version information.",
    company: "Company name in Windows version information.",
    description: "File description in Windows version information.",
    copyright: "Copyright text in Windows version information.",
  },
};

interface Token {
  text: string;
  start: number;
  end: number;
}

interface RecordScope {
  tag?: string;
  delimiter: "{" | "[";
  start: number;
  end: number;
  fields: Token[];
}

function scanManifest(file: string, source: string, offset: number) {
  const root = file === "package.blood" ? "Package" : file === "workspace.blood" ? "Workspace" : undefined;
  if (!root) return;
  const tokens: Token[] = [];
  for (const match of source.matchAll(/\/\/[^\r\n]*|"(?:\\[\s\S]|[^"\\])*(?:"|$)|[A-Za-z_]\w*|\S/g)) {
    const start = match.index;
    const text = match[0];
    const end = start + text.length;
    if (start <= offset && (text.startsWith("//") && offset <= end || text.startsWith('"') && offset < end)) return;
    if (!text.startsWith("//")) tokens.push({ text, start, end });
  }
  if (tokens[0]?.text !== root || tokens[1]?.text !== "{") return;
  const scopes: RecordScope[] = [];
  const stack: RecordScope[] = [];
  for (const [index, token] of tokens.entries()) {
    const current = stack.at(-1);
    if (token.text === "{" || token.text === "[") {
      const tag = token.text === "{" ? tokens[index - 1]?.text : undefined;
      const recordTag = tag === "Git" && current?.tag === "Grant" ? "GrantSource.Git"
        : tag === "Link" && current?.tag === "Ffi" ? "Ffi.LegacyLink" : tag;
      const scope: RecordScope = {
        tag: recordTag,
        delimiter: token.text, start: token.end, end: source.length, fields: [],
      };
      stack.push(scope);
      scopes.push(scope);
    } else if (current?.delimiter === "{" && token.text === "}" ||
      current?.delimiter === "[" && token.text === "]") {
      current.end = token.start;
      stack.pop();
    } else if (current?.delimiter === "{" && tokens[index + 1]?.text === ":" && /^[A-Za-z_]\w*$/.test(token.text)) {
      current.fields.push(token);
    }
  }
  const scope = scopes.reverse().find(scope => scope.start <= offset && offset <= scope.end);
  if (!scope?.tag || !Object.hasOwn(manifestFields, scope.tag)) return;
  return { tokens, scope, tag: scope.tag };
}

export function manifestFieldAt(file: string, source: string, offset: number) {
  const manifest = scanManifest(file, source, offset);
  if (!manifest) return;
  const key = manifest.scope.fields.find(field => field.start <= offset && offset < field.end);
  const fields = manifestFields[manifest.tag];
  if (key && Object.hasOwn(fields, key.text)) {
    return { key: key.text, description: fields[key.text], start: key.start, end: key.end };
  }
}

export function manifestFieldCompletions(file: string, source: string, offset: number) {
  const manifest = scanManifest(file, source, offset);
  if (!manifest) return;
  const { tokens, scope, tag } = manifest;
  const word = tokens.find(token => token.start <= offset && offset <= token.end && /^[A-Za-z_]\w*$/.test(token.text));
  const start = word?.start ?? offset;
  const end = word?.end ?? offset;
  const previous = tokens.reverse().find(token => token.end <= start);
  const existingKey = scope.fields.find(field => field.start === start);
  if (!existingKey && (!previous || previous.text === ":" || previous.text === "." ||
    previous.text !== "{" && previous.text !== "," && !source.slice(previous.end, start).includes("\n"))) return;
  const written = new Set(scope.fields.filter(field => field !== existingKey).map(field => field.text));
  if (tag === "Ffi") {
    if (written.has("links")) {
      for (const section of legacyLinkSections) written.add(section);
    } else if (legacyLinkSections.some(section => written.has(section))) {
      written.add("links");
    }
  }
  return { tag, start, end, hasColon: !!existingKey, fields: Object.keys(manifestFields[tag]).filter(key => !written.has(key)) };
}
