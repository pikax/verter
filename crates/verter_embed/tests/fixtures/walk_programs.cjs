// What TypeScript itself finds behind every import of a program, over files
// that exist nowhere.
//
// Usage: node walk_programs.cjs <typescript.js>, with a list of
// `{ configuration, roots, files }` as JSON on standard input, where `files`
// gives texts by path. Prints for each a line for every import TypeScript
// resolves on its way from the roots: `importer specifier -> target`, with
// ` (package)` after one inside a package and `-` for one that leads nowhere.
const fs = require("node:fs");
const path = require("node:path");

const ts = require(path.resolve(process.argv[2]));

const answers = JSON.parse(fs.readFileSync(0, "utf8")).map(({ configuration, roots, files }) => {
  const paths = Object.keys(files);
  const lines = new Set();
  const host = {
    useCaseSensitiveFileNames: () => true,
    getCanonicalFileName: (name) => name,
    getCurrentDirectory: () => "/",
    getNewLine: () => "\n",
    getDefaultLibFileName: () => "/lib.d.ts",
    fileExists: (name) => Object.hasOwn(files, name),
    readFile: (name) => files[name],
    directoryExists: (name) => paths.some((file) => file.startsWith(`${name}/`)),
    getDirectories: () => [],
    readDirectory: () => [],
    realpath: (name) => name,
    writeFile: () => {},
    getSourceFile: (name, target) =>
      Object.hasOwn(files, name) ? ts.createSourceFile(name, files[name], target) : undefined,
    resolveModuleNameLiterals: (names, importer, redirected, options) =>
      names.map(({ text }) => {
        const found = ts.resolveModuleName(text, importer, options, host, undefined, redirected);
        return note(importer, text, found, found.resolvedModule);
      }),
    resolveTypeReferenceDirectiveReferences: (names, importer, redirected, options) =>
      names.map((name) => {
        const text = typeof name === "string" ? name : name.fileName;
        const found = ts.resolveTypeReferenceDirective(text, importer, options, host, redirected);
        return note(importer, text, found, found.resolvedTypeReferenceDirective);
      }),
  };
  function note(importer, specifier, found, target) {
    const inPackage = target?.isExternalLibraryImport ? " (package)" : "";
    lines.add(`${importer} ${specifier} -> ${target?.resolvedFileName ?? "-"}${inPackage}`);
    return found;
  }
  const read = ts.readConfigFile(configuration, host.readFile);
  if (read.error) throw new Error(ts.flattenDiagnosticMessageText(read.error.messageText, "\n"));
  const { options, projectReferences } = ts.parseJsonConfigFileContent(
    read.config,
    { ...host, useCaseSensitiveFileNames: true },
    path.posix.dirname(configuration),
    undefined,
    configuration,
  );
  ts.createProgram({
    rootNames: roots,
    options: { ...options, noLib: true, types: [] },
    projectReferences,
    host,
  });
  return [...lines];
});
process.stdout.write(JSON.stringify(answers));
