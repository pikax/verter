// Where TypeScript itself takes imports, over files that exist nowhere.
//
// Usage: node resolve_modules.cjs <typescript.js>, with a list of
// `{ options, files, importer, specifiers }` as JSON on standard input. Prints
// for each the files its specifiers lead to, `-` for one that leads nowhere.
const fs = require("node:fs");
const path = require("node:path");

const ts = require(path.resolve(process.argv[2]));

const answers = JSON.parse(fs.readFileSync(0, "utf8")).map((program) => {
  const files = new Set(program.files);
  const directory = path.posix.dirname(program.importer);
  const host = {
    useCaseSensitiveFileNames: true,
    fileExists: (name) => files.has(name),
    readFile: (name) => (files.has(name) ? "" : undefined),
    directoryExists: (name) => program.files.some((file) => file.startsWith(`${name}/`)),
    readDirectory: () => [],
    realpath: (name) => name,
    getCurrentDirectory: () => directory,
  };
  const { options } = ts.parseJsonConfigFileContent(
    { compilerOptions: { allowJs: true, noEmit: true, ...program.options } },
    host,
    directory,
    undefined,
    `${directory}/tsconfig.json`,
  );
  return program.specifiers.map(
    (name) =>
      ts.resolveModuleName(name, program.importer, options, host).resolvedModule
        ?.resolvedFileName ?? "-",
  );
});
process.stdout.write(JSON.stringify(answers));
