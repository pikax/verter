// A TypeScript program over one virtual project, answered from what
// `verter_embed` supplies and TypeScript's own library files.
//
// Usage: node typescript_host.cjs <typescript.js>, with the project as JSON on
// standard input. Prints the diagnostics as JSON, in UTF-16 offsets.
const fs = require("node:fs");
const path = require("node:path");

const typescript = path.resolve(process.argv[2]);
const ts = require(typescript);
const project = JSON.parse(fs.readFileSync(0, "utf8"));

const files = new Map([...project.documents, ...project.files]);
const targets = new Map(
  project.imports.map(([importer, kind, specifier, target, isPackage]) => [
    JSON.stringify([importer, kind, specifier]),
    { target, isPackage },
  ]),
);
const unknown = [];

function targetOf(importer, kind, specifier) {
  const found = targets.get(JSON.stringify([importer, kind, specifier]));
  if (!found) unknown.push(`${kind} ${specifier} in ${importer}`);
  if (!found?.target) return undefined;
  const name = found.target;
  const extension = /\.d\.[cm]?ts$/.exec(name)?.[0] ?? path.extname(name);
  return { resolvedFileName: name, extension, isExternalLibraryImport: found.isPackage };
}

const libraries = path.dirname(typescript).replaceAll("\\", "/");
const { options, errors } = ts.convertCompilerOptionsFromJson(project.options, "/");
const read = (name) =>
  files.get(name) ??
  (/^lib\..*d\.ts$/.test(path.posix.basename(name)) && path.posix.dirname(name) === libraries
    ? fs.readFileSync(name, "utf8")
    : undefined);

const host = {
  getSourceFile(name, languageVersion) {
    const text = read(name);
    return text === undefined ? undefined : ts.createSourceFile(name, text, languageVersion);
  },
  readFile: read,
  fileExists: (name) => read(name) !== undefined,
  writeFile() {
    throw new Error("nothing is written");
  },
  getDefaultLibFileName: (chosen) => `${libraries}/${ts.getDefaultLibFileName(chosen)}`,
  getDefaultLibLocation: () => libraries,
  getCurrentDirectory: () => "/",
  getCanonicalFileName: (name) => name,
  useCaseSensitiveFileNames: () => true,
  getNewLine: () => "\n",
  resolveModuleNameLiterals: (names, importer) =>
    names.map((name) => ({ resolvedModule: targetOf(importer, "Module", name.text) })),
  resolveTypeReferenceDirectiveReferences: (references, importer) =>
    references.map((reference) => {
      const target = targetOf(importer, "TypeReference", reference.fileName ?? reference);
      return { resolvedTypeReferenceDirective: target && { ...target, primary: false } };
    }),
};

const roots = project.documents.map(([name]) => name);
const program = ts.createProgram(roots, options, host);
const diagnostics = [...errors, ...ts.getPreEmitDiagnostics(program)].map((diagnostic) => ({
  file: diagnostic.file?.fileName ?? null,
  start: diagnostic.start ?? 0,
  length: diagnostic.length ?? 0,
  code: diagnostic.code,
  message: ts.flattenDiagnosticMessageText(diagnostic.messageText, "\n"),
}));
process.stdout.write(JSON.stringify({ diagnostics, unknown }));
