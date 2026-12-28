// A TypeScript program over one virtual project, answered from what
// `verter_embed` supplies and TypeScript's own library files.
//
// Usage: node typescript_host.cjs <typescript.js>, with the project as JSON on
// standard input. Prints the diagnostics as JSON, in UTF-16 offsets. With
// `follow`, a list of files, it prints instead where the names in those files
// lead: every declaration in a document once, with the first name that led
// there. With `declared` it prints where the names are that each document
// declares.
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
    if (text === undefined) return undefined;
    // As `tsc` does: the comments of a declaration file say nothing of its types.
    const jsDocParsingMode = /\.d\.[cm]?ts$/.test(name)
      ? ts.JSDocParsingMode.ParseForTypeErrors
      : ts.JSDocParsingMode.ParseAll;
    const version = typeof languageVersion === "object" ? languageVersion : { languageVersion };
    return ts.createSourceFile(name, text, { ...version, jsDocParsingMode });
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

const program = ts.createProgram(project.roots, options, host);

function follow(names) {
  const checker = program.getTypeChecker();
  const documents = new Set(project.documents.map(([name]) => name));
  const led = new Map();
  for (const name of names) {
    const file = program.getSourceFile(name);
    const visit = (node) => {
      if (ts.isIdentifier(node)) {
        let symbol = checker.getSymbolAtLocation(node);
        if (symbol && symbol.flags & ts.SymbolFlags.Alias)
          symbol = checker.getAliasedSymbol(symbol);
        for (const declaration of symbol?.declarations ?? []) {
          if (ts.isSourceFile(declaration)) continue;
          const target = declaration.getSourceFile();
          const declared = ts.getNameOfDeclaration(declaration) ?? declaration;
          if (declared === node || !documents.has(target.fileName)) continue;
          const at = [target.fileName, declared.getStart(target), declared.getEnd()];
          const key = JSON.stringify(at);
          if (!led.has(key)) led.set(key, [name, node.getStart(file), node.getEnd(), ...at]);
        }
      }
      node.jsDoc?.forEach(visit);
      ts.forEachChild(node, visit);
    };
    visit(file);
  }
  return [...led.values()];
}

// Each file the program holds, with the names it declares as TypeScript binds
// them. Only an import is left out, which leads on to what it names, and a
// declaration without a name.
function declared() {
  // Asking for the checker binds the files.
  program.getTypeChecker();
  return program.getSourceFiles().map((file) => {
    const found = new Map();
    const visit = (node) => {
      const symbol = ts.isSourceFile(node) ? undefined : node.symbol;
      if (symbol && !(symbol.flags & ts.SymbolFlags.Alias)) {
        const named = ts.getNameOfDeclaration(node);
        if (named || symbol.escapedName === "default") {
          const at = [(named ?? node).getStart(file), (named ?? node).getEnd()];
          found.set(at.join(), at);
        }
      }
      node.jsDoc?.forEach(visit);
      ts.forEachChild(node, visit);
    };
    visit(file);
    return [file.fileName, [...found.values()]];
  });
}

// The packages the configuration names in `types` that were not found. The
// program does not know of them: `types` is not among its options.
function missingTypes() {
  return project.imports
    .filter(([importer, , , target]) => !files.has(importer) && !target)
    .map(([importer, , specifier]) => ({
      file: importer,
      start: 0,
      length: 0,
      code: 2688,
      message: `Cannot find type definition file for '${specifier}'.`,
    }));
}

function check() {
  const reported = [...errors, ...ts.getPreEmitDiagnostics(program)].map((diagnostic) => ({
    file: diagnostic.file?.fileName ?? null,
    start: diagnostic.start ?? 0,
    length: diagnostic.length ?? 0,
    code: diagnostic.code,
    message: ts.flattenDiagnosticMessageText(diagnostic.messageText, "\n"),
  }));
  return [...missingTypes(), ...reported];
}

const answer = project.declared
  ? { declared: declared() }
  : project.follow
    ? { led: follow(project.follow) }
    : { diagnostics: check() };
process.stdout.write(JSON.stringify({ ...answer, unknown }));
