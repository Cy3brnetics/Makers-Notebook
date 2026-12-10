// Language ids, display names and file-name rules. Plain data with no
// CodeMirror imports, so language detection (../langdetect.ts) and the
// grammar loaders can share it without importing the whole editor.

/** Grammars bundled with the editor: available synchronously. */
export type EagerLanguageId = "markdown" | "cpp" | "scad" | "plain" | "text";
/** Grammars fetched on demand, each in its own chunk. */
export type LazyLanguageId =
  | "rust"
  | "javascript"
  | "jsx"
  | "typescript"
  | "tsx"
  | "svelte"
  | "css"
  | "html"
  | "json"
  | "toml"
  | "yaml"
  | "python"
  | "shell"
  | "php"
  | "go"
  | "sql"
  | "xml"
  | "java"
  | "kotlin"
  | "csharp"
  | "scala"
  | "dart"
  | "swift"
  | "lua"
  | "perl"
  | "ruby"
  | "r"
  | "julia"
  | "haskell"
  | "erlang"
  | "clojure"
  | "groovy"
  | "scss"
  | "less"
  | "sass"
  | "dockerfile"
  | "nginx"
  | "powershell"
  | "protobuf"
  | "cmake"
  | "diff"
  | "ini"
  | "verilog"
  | "vhdl"
  | "asm"
  | "matlab"
  | "fortran"
  | "pascal"
  | "tcl"
  | "scheme"
  | "ocaml"
  | "fsharp"
  | "vb";
/**
 * `plain` means no grammar knows the file: it is coloured by standard syntax
 * (./generic.ts). `text` is the user's explicit "Plain text": no colours at all.
 */
export type LanguageId = EagerLanguageId | LazyLanguageId;

/** Display names for the language chip. */
export const LANGUAGE_NAMES: Record<LanguageId, string> = {
  plain: "Standard syntax", text: "Plain text", markdown: "Markdown", cpp: "C/C++", scad: "OpenSCAD",
  rust: "Rust", javascript: "JavaScript", jsx: "JSX", typescript: "TypeScript", tsx: "TSX", svelte: "Svelte",
  css: "CSS", html: "HTML", json: "JSON", toml: "TOML", yaml: "YAML", python: "Python", shell: "Shell",
  php: "PHP", go: "Go", sql: "SQL", xml: "XML", java: "Java", kotlin: "Kotlin", csharp: "C#", scala: "Scala",
  dart: "Dart", swift: "Swift", lua: "Lua", perl: "Perl", ruby: "Ruby", r: "R", julia: "Julia", haskell: "Haskell",
  erlang: "Erlang", clojure: "Clojure", groovy: "Groovy", scss: "SCSS", less: "Less", sass: "Sass",
  dockerfile: "Dockerfile", nginx: "nginx", powershell: "PowerShell", protobuf: "Protobuf", cmake: "CMake",
  diff: "Diff", ini: "INI / properties", verilog: "Verilog", vhdl: "VHDL", asm: "Assembly", matlab: "MATLAB / Octave",
  fortran: "Fortran", pascal: "Pascal", tcl: "Tcl", scheme: "Scheme", ocaml: "OCaml", fsharp: "F#", vb: "Visual Basic",
};

export const EXTENSIONS: Record<string, LanguageId> = {
  md: "markdown", markdown: "markdown", mdx: "markdown",
  scad: "scad",
  ino: "cpp", pde: "cpp", c: "cpp", cc: "cpp", cpp: "cpp", cxx: "cpp", h: "cpp", hh: "cpp", hpp: "cpp", hxx: "cpp",
  rs: "rust",
  js: "javascript", mjs: "javascript", cjs: "javascript",
  jsx: "jsx",
  ts: "typescript", mts: "typescript", cts: "typescript",
  tsx: "tsx",
  svelte: "svelte",
  css: "css",
  html: "html", htm: "html",
  json: "json", jsonc: "json", webmanifest: "json", geojson: "json",
  toml: "toml",
  yaml: "yaml", yml: "yaml",
  py: "python", pyi: "python", pyw: "python",
  sh: "shell", bash: "shell", zsh: "shell", ksh: "shell",
  php: "php", phtml: "php", php3: "php", php4: "php", php5: "php", php7: "php", php8: "php", phps: "php",
  go: "go", sql: "sql", psql: "sql", mysql: "sql",
  xml: "xml", xsd: "xml", xsl: "xml", xslt: "xml", svg: "xml", plist: "xml", kicad_sym: "plain", rss: "xml", atom: "xml", csproj: "xml", vcxproj: "xml", launch: "xml", urdf: "xml",
  java: "java", kt: "kotlin", kts: "kotlin", cs: "csharp", scala: "scala", sc: "scala", dart: "dart", swift: "swift",
  lua: "lua", pl: "perl", pm: "perl", rb: "ruby", rake: "ruby", gemspec: "ruby", r: "r", jl: "julia",
  hs: "haskell", erl: "erlang", hrl: "erlang", clj: "clojure", cljs: "clojure", edn: "clojure", groovy: "groovy", gradle: "groovy",
  scss: "scss", less: "less", sass: "sass",
  dockerfile: "dockerfile", conf: "ini", ps1: "powershell", psm1: "powershell", proto: "protobuf", cmake: "cmake",
  diff: "diff", patch: "diff", ini: "ini", cfg: "ini", properties: "ini", env: "ini",
  v: "verilog", sv: "verilog", svh: "verilog", vhd: "vhdl", vhdl: "vhdl",
  s: "asm", asm: "asm", m: "matlab", f: "fortran", f90: "fortran", f95: "fortran", for: "fortran",
  pas: "pascal", pp: "pascal", tcl: "tcl", scm: "scheme", ss: "scheme", rkt: "scheme", ml: "ocaml", mli: "ocaml", fs: "fsharp", fsx: "fsharp", vb: "vb", bas: "vb",
};

/** Whole file names (lower case) that carry no telling extension. */
export const FILENAMES: Record<string, LanguageId> = {
  "cargo.lock": "toml",
  pkgbuild: "shell",
  ".bashrc": "shell", ".bash_profile": "shell", ".profile": "shell",
  ".zshrc": "shell", ".zshenv": "shell", ".zprofile": "shell",
  ".envrc": "shell",
  dockerfile: "dockerfile", containerfile: "dockerfile", "cmakelists.txt": "cmake", "nginx.conf": "nginx",
  gemfile: "ruby", rakefile: "ruby", "jenkinsfile": "groovy", ".editorconfig": "ini", ".gitconfig": "ini", "platformio.ini": "ini",
};

export function languageFor(path: string): LanguageId {
  const lower = path.toLowerCase();
  const name = lower.split(/[\\/]/).pop() ?? "";
  if (Object.hasOwn(FILENAMES, name)) return FILENAMES[name];
  const ext = name.split(".").pop() ?? "";
  return Object.hasOwn(EXTENSIONS, ext) ? EXTENSIONS[ext] : "plain";
}
