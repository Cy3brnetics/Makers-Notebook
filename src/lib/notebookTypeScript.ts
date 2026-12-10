// Compile cell text as a standalone script. The notebook runtime evaluates the emitted JavaScript.
export async function compileNotebookTypeScript(source: string) {
  const { default: ts } = await import("typescript");
  const result = ts.transpileModule(source, {
    fileName: "cell.ts",
    reportDiagnostics: true,
    compilerOptions: {
      target: ts.ScriptTarget.ES2020,
      moduleDetection: ts.ModuleDetectionKind.Legacy,
    },
  });
  const errors = result.diagnostics?.filter(d => d.category === ts.DiagnosticCategory.Error) ?? [];
  if (errors.length) {
    const diagnostic = errors.map(d => {
      const pos = d.file && d.start !== undefined && d.file.getLineAndCharacterOfPosition(d.start);
      const location = pos ? `cell.ts:${pos.line + 1}:${pos.character + 1}` : "cell.ts";
      return `${location} TS${d.code}: ${ts.flattenDiagnosticMessageText(d.messageText, "\n")}`;
    }).join("\n");
    return { diagnostic };
  }
  return { javascript: result.outputText };
}
