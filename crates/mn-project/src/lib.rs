//! Project file access shared by the desktop app and the server: path
//! resolution inside a root, directory listings, the editor's file view
//! (encoding, line endings, Trojan Source findings) and atomic writes.

use mn_file_engine::{self as fe, Encoding, LineEndingStyle};
use serde::Serialize;
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

pub type Result<T> = std::result::Result<T, String>;

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

/// Resolve a project-relative path, refusing anything that escapes the root
/// (including through symlinks of the nearest existing ancestor).
pub fn resolve(root: &Path, rel: &str) -> Result<PathBuf> {
    let relp = Path::new(rel);
    if relp.is_absolute() || relp.components().any(|c| matches!(c, Component::ParentDir | Component::Prefix(_))) {
        return Err(format!("path {} is outside the project", relp.display()));
    }
    let full = root.join(relp);
    let mut probe = full.as_path();
    while !probe.exists() {
        probe = probe.parent().ok_or("invalid path")?;
    }
    let canon = probe.canonicalize().map_err(err)?;
    let root_canon = root.canonicalize().map_err(err)?;
    if !canon.starts_with(&root_canon) {
        return Err(format!("path {} resolves outside the project", relp.display()));
    }
    Ok(full)
}

pub fn encoding_id(e: Encoding) -> &'static str {
    match e {
        Encoding::Utf8 => "utf-8",
        Encoding::Utf8Bom => "utf-8-bom",
        Encoding::Utf16Le => "utf-16le",
        Encoding::Utf16Be => "utf-16be",
        Encoding::Utf32Le => "utf-32le",
        Encoding::Utf32Be => "utf-32be",
        Encoding::Legacy => "latin-1",
        Encoding::Binary => "binary",
    }
}

pub fn encoding_from_id(s: &str) -> Result<Encoding> {
    Ok(match s {
        "utf-8" => Encoding::Utf8,
        "utf-8-bom" => Encoding::Utf8Bom,
        "utf-16le" => Encoding::Utf16Le,
        "utf-16be" => Encoding::Utf16Be,
        "utf-32le" => Encoding::Utf32Le,
        "utf-32be" => Encoding::Utf32Be,
        "latin-1" => Encoding::Legacy,
        other => return Err(format!("cannot save with encoding {other}")),
    })
}

pub fn eol_id(s: LineEndingStyle) -> &'static str {
    match s {
        LineEndingStyle::Lf => "lf",
        LineEndingStyle::Crlf => "crlf",
        LineEndingStyle::Cr => "cr",
        LineEndingStyle::Mixed => "mixed",
        LineEndingStyle::None => "none",
    }
}

/// Write via temp file + fsync + rename so a crash never leaves a torn file.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let tmp = dir.join(format!(".{name}.mn-tmp"));
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    if let Ok(meta) = fs::metadata(path) {
        let _ = fs::set_permissions(&tmp, meta.permissions());
    }
    fs::rename(&tmp, path)
}

#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
}

/// Names hidden from the file tree.
pub const HIDDEN: &[&str] = &[".git", ".jj", "node_modules", "target", ".DS_Store"];

/// List `dir` (absolute) whose project-relative path is `rel`: folders
/// first, then case-insensitive by name.
pub fn list_dir(dir: &Path, rel: &str) -> Result<Vec<DirEntry>> {
    let mut out: Vec<DirEntry> = fs::read_dir(dir)
        .map_err(err)?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if HIDDEN.contains(&name.as_str()) || name.ends_with(".mn-tmp") || name.ends_with(".mn-sync-tmp") {
                return None;
            }
            let is_dir = e.file_type().ok()?.is_dir();
            let path = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            Some(DirEntry { name, path, is_dir })
        })
        .collect();
    out.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    Ok(out)
}

#[derive(Serialize, Debug)]
pub struct Finding {
    pub threat: String,
    pub codepoint: String,
    pub offset_utf16: usize,
    pub line: usize,
    pub column: usize,
}

#[derive(Serialize, Debug)]
pub struct FileView {
    pub path: String,
    pub kind: String,
    pub mime: &'static str,
    pub size: u64,
    pub encoding: &'static str,
    pub encoding_label: String,
    pub line_ending: &'static str,
    pub text: Option<String>,
    pub findings: Vec<Finding>,
    pub entropy: Option<f64>,
}

/// Largest file the editor opens.
pub const MAX_EDIT_BYTES: u64 = 16 * 1024 * 1024;
/// Largest file `read_bytes` hands to the webview (PDF datasheets, images).
pub const READ_BYTES_MAX: u64 = 256 * 1024 * 1024;

/// Build the editor's view of `bytes`. `encoding` overrides detection
/// ("Reopen as").
pub fn file_view(path: String, bytes: &[u8], encoding: Option<String>) -> Result<FileView> {
    let size = bytes.len() as u64;
    if size > MAX_EDIT_BYTES {
        return Err(format!("{path} is {} MiB; open files over 16 MiB in the hex view", size / (1024 * 1024)));
    }
    // Encrypted note: never show the armor as text; the editor asks for the passphrase.
    if mn_vault::note::is_armored_bytes(bytes) {
        return Ok(FileView {
            path,
            kind: "EncryptedNote".into(),
            mime: "text/plain",
            size,
            encoding: "utf-8",
            encoding_label: "UTF-8".into(),
            line_ending: "lf",
            text: None,
            findings: Vec::new(),
            entropy: None,
        });
    }
    let (mut profile, mut text) = fe::profile(bytes);
    if let Some(id) = encoding.filter(|e| !e.is_empty() && e != "auto") {
        let enc = encoding_from_id(&id)?;
        // A BOM-less file decoded as UTF-16/32 or UTF-8-BOM: supply the BOM so decode() strips exactly it.
        let with_bom: Vec<u8> = if bytes.starts_with(enc.bom()) { bytes.to_vec() } else { [enc.bom(), bytes].concat() };
        let t = fe::decode(&with_bom, enc).map_err(|_| format!("{path} is not valid {id}"))?;
        profile.encoding = enc;
        profile.findings = fe::scan_unicode(&t);
        profile.line_endings = fe::line_endings(&t);
        text = Some(t);
    }
    // CodeMirror positions are UTF-16 code units; convert byte offsets.
    let findings = match &text {
        Some(t) => profile
            .findings
            .iter()
            .map(|f| Finding {
                threat: format!("{:?}", f.threat),
                codepoint: f.codepoint(),
                offset_utf16: t[..f.offset].encode_utf16().count(),
                line: f.line,
                column: f.column,
            })
            .collect(),
        None => Vec::new(),
    };
    Ok(FileView {
        path,
        kind: format!("{:?}", profile.kind),
        mime: profile.kind.mime(),
        size,
        encoding: encoding_id(profile.encoding),
        encoding_label: profile.encoding.to_string(),
        line_ending: eol_id(profile.line_endings.style()),
        entropy: text.is_none().then(|| fe::shannon_entropy(bytes)),
        text,
        findings,
    })
}

/// Editor text (LF) → file bytes in the file's line-ending style and encoding.
/// Returns the normalised text too (for history and the search index).
pub fn encode_text(text: &str, encoding: &str, line_ending: &str) -> Result<(String, Vec<u8>)> {
    let style = match line_ending {
        "crlf" => LineEndingStyle::Crlf,
        "cr" => LineEndingStyle::Cr,
        _ => LineEndingStyle::Lf,
    };
    let text = fe::normalize_line_endings(text, style);
    let bytes = fe::encode(&text, encoding_from_id(encoding)?).map_err(err)?;
    Ok((text, bytes))
}

/// A project name as typed → the folder name (letters, digits, space, - _).
pub fn clean_name(name: &str) -> Result<String> {
    let clean: String = name.trim().chars().filter(|c| c.is_alphanumeric() || " -_".contains(*c)).collect();
    let clean = clean.trim().to_string();
    if clean.is_empty() {
        return Err("give the project a name (letters, digits, space, - or _)".into());
    }
    Ok(clean)
}

/// Files of a new project from a template (`blank`, `arduino`, `cad`,
/// `arduino_cad`). The browser-only copy is `src/lib/web/local.ts`.
pub fn template_files(clean: &str, template: &str, gitignore: bool) -> Vec<(String, String)> {
    let sketch = clean.replace(' ', "_");
    let arduino = template == "arduino" || template == "arduino_cad";
    let cad = template == "cad" || template == "arduino_cad";
    let mut files: Vec<(String, String)> = vec![
        ("README.md".into(), format!("# {clean}\n\nCreated with Maker's Notebook.\n")),
        ("notes/plan.md".into(), format!("# {clean}\n\n## Todo\n\n- [ ] First step\n\n## Doing\n\n## Done\n")),
    ];
    let build = match template {
        _ if arduino => format!(r#"{{ "enabled": true, "toolchain": "arduino-cli", "fqbn": "arduino:avr:uno", "sketch": "{sketch}" }}"#),
        "pio_esp32" => r#"{ "enabled": true, "toolchain": "platformio", "sketch": "." }"#.to_string(),
        "pico_sdk" => r#"{ "enabled": true, "toolchain": "cmake", "sketch": "." }"#.to_string(),
        "esp_idf" => r#"{ "enabled": true, "toolchain": "custom_script", "sketch": ".", "custom_build_command": "idf.py build", "custom_flash_command": "idf.py flash" }"#.to_string(),
        "micropython" => r#"{ "enabled": true, "toolchain": "custom_script", "sketch": ".", "custom_build_command": "python3 -m py_compile main.py boot.py", "custom_flash_command": "mpremote cp boot.py main.py : + reset" }"#.to_string(),
        _ => r#"{ "enabled": false, "toolchain": "none", "sketch": "." }"#.to_string(),
    };
    let name_json = format!("{:?}", clean); // names are alphanumeric + " -_": Debug quoting is valid JSON
    files.push((".maker/config.json".into(), format!("{{\n  \"schema_version\": 1,\n  \"project_name\": {name_json},\n  \"build\": {build},\n  \"serial\": {{ \"baud\": 115200 }}\n}}\n")));
    if arduino {
        files.push((
            format!("{sketch}/{sketch}.ino"),
            "void setup() {\n  Serial.begin(115200);\n  pinMode(LED_BUILTIN, OUTPUT);\n}\n\nvoid loop() {\n  digitalWrite(LED_BUILTIN, !digitalRead(LED_BUILTIN));\n  Serial.print(\"uptime:\");\n  Serial.println(millis() / 1000);\n  delay(500);\n}\n".into(),
        ));
    }
    if cad {
        files.push((
            "cad/enclosure.scad".into(),
            "// Box width\nwidth = 70; // [30:150]\n// Box depth\ndepth = 50; // [30:150]\n// Box height\nheight = 30; // [10:80]\nwall = 2; // [1:0.2:4]\n\ndifference() {\n  cube([width, depth, height]);\n  translate([wall, wall, wall]) cube([width - 2 * wall, depth - 2 * wall, height]);\n}\n".into(),
        ));
    }
    let ident: String = sketch.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' }).collect();
    match template {
        "pio_esp32" => {
            files.push(("platformio.ini".into(), "; PlatformIO project: https://docs.platformio.org/page/projectconf.html\n[platformio]\ndefault_envs = esp32dev\n\n[env:esp32dev]\nplatform = espressif32\nboard = esp32dev\nframework = arduino\nmonitor_speed = 115200\nlib_deps =\n".into()));
            files.push(("src/main.cpp".into(), "#include <Arduino.h>\n\nconst int LED_PIN = 2;\n\nvoid setup() {\n  Serial.begin(115200);\n  pinMode(LED_PIN, OUTPUT);\n}\n\nvoid loop() {\n  digitalWrite(LED_PIN, !digitalRead(LED_PIN));\n  Serial.printf(\"uptime: %lu s\\n\", millis() / 1000);\n  delay(500);\n}\n".into()));
            files.push(("include/README".into(), "Project headers go here (for example secrets.h, kept out of git).\n".into()));
            files.push(("lib/README".into(), "Project-private libraries go here; registry libraries go in platformio.ini lib_deps (Library → Code).\n".into()));
        }
        "esp_idf" => {
            files.push(("CMakeLists.txt".into(), format!("cmake_minimum_required(VERSION 3.16)\ninclude($ENV{{IDF_PATH}}/tools/cmake/project.cmake)\nproject({ident})\n")));
            files.push(("main/CMakeLists.txt".into(), "idf_component_register(SRCS \"main.c\" INCLUDE_DIRS \".\")\n".into()));
            files.push(("main/main.c".into(), "#include <stdio.h>\n#include \"freertos/FreeRTOS.h\"\n#include \"freertos/task.h\"\n#include \"esp_log.h\"\n\nstatic const char *TAG = \"app\";\n\nvoid app_main(void)\n{\n    int n = 0;\n    while (1) {\n        ESP_LOGI(TAG, \"tick %d\", n++);\n        vTaskDelay(pdMS_TO_TICKS(1000));\n    }\n}\n".into()));
        }
        "micropython" => {
            files.push(("boot.py".into(), "# Runs on every boot, before main.py.\n".into()));
            files.push(("main.py".into(), "from machine import Pin\nimport time\n\nled = Pin(2, Pin.OUT)  # Pico: Pin(\"LED\", Pin.OUT)\n\nwhile True:\n    led.toggle()\n    print(\"uptime:\", time.ticks_ms() // 1000)\n    time.sleep(0.5)\n".into()));
            files.push(("lib/README.md".into(), "Copy MicroPython modules here; `mpremote cp -r lib :` puts them on the board.\n".into()));
        }
        "pico_sdk" => {
            files.push(("CMakeLists.txt".into(), format!("cmake_minimum_required(VERSION 3.13)\n# Needs PICO_SDK_PATH set to a pico-sdk checkout.\ninclude($ENV{{PICO_SDK_PATH}}/external/pico_sdk_import.cmake)\nproject({ident} C CXX ASM)\nset(CMAKE_C_STANDARD 11)\npico_sdk_init()\n\nadd_executable({ident} main.c)\ntarget_link_libraries({ident} pico_stdlib)\npico_enable_stdio_usb({ident} 1)\npico_enable_stdio_uart({ident} 0)\npico_add_extra_outputs({ident})\n")));
            files.push(("main.c".into(), "#include <stdio.h>\n#include \"pico/stdlib.h\"\n\nint main(void)\n{\n    stdio_init_all();\n    const uint LED_PIN = PICO_DEFAULT_LED_PIN;\n    gpio_init(LED_PIN);\n    gpio_set_dir(LED_PIN, GPIO_OUT);\n    while (true) {\n        gpio_put(LED_PIN, !gpio_get(LED_PIN));\n        printf(\"uptime: %lu s\\n\", (unsigned long)(to_ms_since_boot(get_absolute_time()) / 1000));\n        sleep_ms(500);\n    }\n}\n".into()));
        }
        _ => {}
    }
    if gitignore {
        let extra = match template {
            "pio_esp32" => ".pio/\ninclude/secrets.h\n",
            "esp_idf" => "sdkconfig.old\nmanaged_components/\n",
            "micropython" => "__pycache__/\n",
            _ => "",
        };
        files.push((".gitignore".into(), format!("build/\n*.stl\n*.3mf\n.maker/config.local.json\n# Secrets\n.env\n.env.*\n*.pem\n*.key\nid_rsa*\nid_ed25519*\n{extra}")));
    }
    // Always: keeps the app's caches and local state out of version control.
    files.push((".maker/.gitignore".into(), mn_privacy::MAKER_GITIGNORE.into()));
    files
}

/// The project starters `template_files` knows, for the New project dialog.
pub const TEMPLATES: &[(&str, &str, &str)] = &[
    ("blank", "Notebook", "Notes, Kanban plan, no build"),
    ("arduino", "Arduino sketch", "Uno sketch with serial output, build enabled"),
    ("cad", "OpenSCAD part", "Parametric enclosure with customizer"),
    ("arduino_cad", "Arduino + enclosure", "Sketch plus a parametric case"),
    ("pio_esp32", "PlatformIO ESP32", "Arduino framework on an ESP32 DevKit, platformio.ini with lib_deps"),
    ("esp_idf", "ESP-IDF", "Espressif's native framework: app_main with a FreeRTOS loop (idf.py)"),
    ("micropython", "MicroPython", "main.py and boot.py, copied to the board with mpremote"),
    ("pico_sdk", "Raspberry Pi Pico SDK", "C with CMake and pico_stdlib, USB serial output"),
];

#[cfg(test)]
mod tests {
    #[test]
    fn templates_have_valid_config() {
        for (t, _, _) in super::TEMPLATES {
            let files = super::template_files("Line Follower", t, true);
            let cfg = files.iter().find(|f| f.0 == ".maker/config.json").unwrap();
            assert!(cfg.1.contains("\"project_name\": \"Line Follower\""), "{}", cfg.1);
            assert!(cfg.1.trim_start().starts_with('{') && cfg.1.trim_end().ends_with('}'));
        }
        assert!(super::template_files("x", "arduino", false).iter().any(|f| f.0 == "x/x.ino"));
        let pio = super::template_files("Jelly Player", "pio_esp32", true);
        assert!(pio.iter().any(|f| f.0 == "platformio.ini" && f.1.contains("[env:esp32dev]")) && pio.iter().any(|f| f.0 == "src/main.cpp"));
        assert!(pio.iter().find(|f| f.0 == ".maker/config.json").unwrap().1.contains("\"toolchain\": \"platformio\""));
        assert!(pio.iter().find(|f| f.0 == ".gitignore").unwrap().1.contains(".pio/"));
        assert!(pio.iter().any(|f| f.0 == ".maker/.gitignore" && f.1.contains("/cache/")));
        assert!(super::template_files("x", "blank", false).iter().any(|f| f.0 == ".maker/.gitignore"), "even without a project .gitignore");
        let idf = super::template_files("Jelly Player", "esp_idf", false);
        assert!(idf.iter().find(|f| f.0 == "CMakeLists.txt").unwrap().1.contains("project(jelly_player)"));
        assert!(super::template_files("x", "pico_sdk", false).iter().any(|f| f.0 == "main.c"));
        for (t, _, _) in super::TEMPLATES {
            let cfg = super::template_files("x", t, false).into_iter().find(|f| f.0 == ".maker/config.json").unwrap().1;
            let v: serde_json::Value = serde_json::from_str(&cfg).unwrap_or_else(|e| panic!("{t}: {e}: {cfg}"));
            assert!(v["build"]["toolchain"].is_string());
        }
        assert!(super::clean_name("  ../evil  ").unwrap() == "evil");
    }

    use super::*;

    #[test]
    fn resolve_refuses_escapes() {
        let d = tempfile::tempdir().unwrap();
        assert!(resolve(d.path(), "a/b.md").is_ok());
        assert!(resolve(d.path(), "../x").is_err());
        assert!(resolve(d.path(), "/etc/passwd").is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc", d.path().join("out")).unwrap();
            assert!(resolve(d.path(), "out/passwd").is_err());
        }
    }

    #[test]
    fn view_and_encode_round_trip() {
        let v = file_view("a.txt".into(), b"one\r\ntwo\r\n", None).unwrap();
        assert_eq!(v.line_ending, "crlf");
        assert_eq!(v.encoding, "utf-8");
        let (_, b) = encode_text("one\ntwo\n", v.encoding, v.line_ending).unwrap();
        assert_eq!(b, b"one\r\ntwo\r\n");
    }

    #[test]
    fn listing_order_and_hidden() {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir(d.path().join("zdir")).unwrap();
        fs::create_dir(d.path().join(".git")).unwrap();
        fs::write(d.path().join("B.md"), "").unwrap();
        fs::write(d.path().join("a.md"), "").unwrap();
        fs::write(d.path().join(".a.md.mn-tmp"), "").unwrap();
        let names: Vec<String> = list_dir(d.path(), "").unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["zdir", "a.md", "B.md"]);
    }
}
