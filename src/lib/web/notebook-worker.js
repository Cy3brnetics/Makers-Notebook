// Runs as a classic blob worker inside an opaque-origin sandbox.
self.onmessage = async ({ data: { code, lang, files, inputs }, ports: [reply] }) => {
  let text = "";
  function write(value) {
    const line = String(value);
    if (text.length + line.length >= 1048576) throw Error("Cell output limit exceeded");
    text += line + "\n";
  }
  try {
    let value;
    if (lang === "python" || lang === "py" || lang === "python3") {
      // The loader receives only the bundled resources. CSP independently
      // blocks network access even when a cell reaches the JS bridge.
      const base = "https://runtime.invalid/";
      self.fetch = async (url) => {
        const file = files[String(url).slice(base.length)];
        if (!String(url).startsWith(base) || !(file instanceof Blob))
          throw Error("Network unavailable in browser cells");
        return new Response(file);
      };
      const python = await loadPyodide({
        indexURL: base,
        jsglobals: Object.create(null),
        stdout: write,
        stderr: write,
        stdin: () => undefined,
      });
      python.globals.set("inputs", python.toPy(inputs));
      value = await python.runPythonAsync(code);
    } else {
      self.inputs = inputs;
      console.log = (...args) => write(args.join(" "));
      value = await (0, eval)(code);
    }
    if (value !== undefined) write(value);
    reply.postMessage({ ok: true, text });
  } catch (error) {
    reply.postMessage({ ok: false, text: (text + String(error)).slice(0, 1048576) });
  }
};
