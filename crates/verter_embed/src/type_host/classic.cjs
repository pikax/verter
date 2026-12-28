// The program a type host runs in the JavaScript runtime it is given: it loads
// the `typescript` package it is told to and answers queries about positions.
//
// One JSON message per line, in turns. The host sends a request; until the
// answer (`done` or `failed`) is written, every line written asks the host for
// a file and the next line read is its reply. Offsets are UTF-16. The files of
// the project come from the host alone: only TypeScript's own `lib.*.d.ts` are
// read from disk, and, when the host allows them, language-service plugins and
// program transformers.
"use strict";
const fs = require("node:fs");
const path = require("node:path");

let unread = Buffer.alloc(0);
const chunk = Buffer.alloc(1 << 16);
const idle = new Int32Array(new SharedArrayBuffer(4));

function whenReady(operation) {
  for (;;) {
    try {
      return operation();
    } catch (error) {
      if (error.code !== "EAGAIN") throw error;
      Atomics.wait(idle, 0, 0, 1);
    }
  }
}

function receive() {
  const parts = [];
  for (;;) {
    const end = unread.indexOf(10);
    if (end >= 0) {
      parts.push(unread.subarray(0, end));
      unread = unread.subarray(end + 1);
      return JSON.parse(Buffer.concat(parts).toString("utf8"));
    }
    parts.push(unread);
    let length = 0;
    try {
      length = whenReady(() => fs.readSync(0, chunk, 0, chunk.length, null));
    } catch (error) {
      if (error.code !== "EOF") throw error;
    }
    if (length === 0) process.exit(0);
    unread = Buffer.from(chunk.subarray(0, length));
  }
}

function send(message) {
  // Half a surrogate pair is no character, and the host reads none.
  const text = JSON.stringify(message).replace(/\\(?:\\|ud[89a-f]..)/g, (escape) =>
    escape === "\\\\" ? escape : "\\ufffd",
  );
  const bytes = Buffer.from(`${text}\n`, "utf8");
  for (let sent = 0; sent < bytes.length; ) {
    sent += whenReady(() => fs.writeSync(1, bytes, sent));
  }
}

function ask(question) {
  send(question);
  return receive();
}

// Standard output carries the messages, so whatever else is loaded here must
// not print to it, and a failure to load is one of them.
globalThis.console = new (require("node:console").Console)(process.stderr);
process.on("uncaughtException", (error) => {
  send({ failed: String(error?.message ?? error) });
  process.exit(1);
});

const start = receive();
const libraries = path.posix.dirname(start.typescript);
const ts = require(start.typescript);

const texts = new Map();
const stored = new Map();

/** What `make` answers for `key`, kept in `map`. */
function once(map, key, make) {
  if (!map.has(key)) map.set(key, make());
  return map.get(key);
}

const isLibrary = (name) =>
  path.posix.dirname(name) === libraries && /^lib\..*\.?d\.ts$/.test(path.posix.basename(name));

const readFile = (name) =>
  once(texts, name, () => {
    if (!isLibrary(name)) return ask({ read: name }) ?? undefined;
    try {
      return fs.readFileSync(name, "utf8");
    } catch {
      return undefined;
    }
  });
const fileExists = (name) => readFile(name) !== undefined;
const realpath = (name) =>
  isLibrary(name) ? name : once(stored, name, () => ask({ real: name }) ?? name);

/** The parts of a host no file has to be asked for. No directory is listed. */
const directories = {
  useCaseSensitiveFileNames: () => true,
  // Whether a directory exists is known only from the files in it.
  directoryExists: () => true,
  getDirectories: () => [],
  readDirectory: () => [],
};

/** Give virtual documents the options they need; see REQUIRED_COMPILER_OPTIONS. */
function prepare(options) {
  delete options.plugins;
  options.noEmit = true;
  options.allowJs = true;
  options.allowNonTsExtensions = true;
  const complete = /^lib\.(es6|es20\d\d|esnext)(\.full)?\.d\.ts$/;
  if (options.lib) {
    if (!options.lib.some((name) => complete.test(name))) options.lib.push("lib.es2015.d.ts");
    if (!options.lib.includes("lib.dom.d.ts")) options.lib.push("lib.dom.d.ts");
  } else if ((options.target ?? ts.ScriptTarget.ES5) < ts.ScriptTarget.ES2015) {
    options.lib = ["lib.es6.d.ts"];
  }
  // The classic resolution finds no package, not even Vue.
  const { Classic, Bundler, Node10 } = ts.ModuleResolutionKind;
  if (Classic !== undefined && ts.getEmitModuleResolutionKind?.(options) === Classic) {
    const modules = options.module ?? ts.ModuleKind.ES2015;
    const bundles = modules >= ts.ModuleKind.ES2015 && modules <= ts.ModuleKind.ESNext;
    options.moduleResolution = bundles ? Bundler : Node10;
  }
  return options;
}

function configuration(name) {
  if (!name) {
    const { options } = ts.convertCompilerOptionsFromJson(
      { strict: true, target: "esnext", module: "esnext", moduleResolution: "bundler" },
      start.root,
    );
    return { options: prepare(options), roots: [], plugins: [] };
  }
  const { config } = ts.readConfigFile(name, readFile);
  const host = { ...directories, readFile, fileExists, realpath };
  const directory = path.posix.dirname(name);
  const parsed = ts.parseJsonConfigFileContent(config ?? {}, host, directory, {}, name);
  const plugins = parsed.options.plugins ?? [];
  return { options: prepare(parsed.options), roots: parsed.fileNames, plugins };
}

/** A file as the program names it: a component by its virtual document. */
function programName(name) {
  if (!start.components.some((extension) => name.endsWith(extension))) return name;
  return [".ts", ".tsx", ".js", ".jsx"].map((end) => name + end).find(fileExists) ?? name;
}

/** The exports of a module of the project's own code, from disk. */
function projectCode(name, directory) {
  const module = require(require.resolve(name, { paths: [directory] }));
  return module?.default ?? module;
}

/** How many programs with a file of their own are kept of a configuration. */
const KEPT = 4;

/** The files parsed so far, which the programs kept share. */
const documents = ts.createDocumentRegistry(true, start.root);

class Project {
  constructor(name) {
    const { options, roots, plugins } = configuration(name);
    this.options = options;
    this.roots = new Set([...roots, ...start.roots].map(programName));
    this.added = [];
    this.programs = new Map();
    this.dropped = new Map();
    this.version = 0;
    const directory = name ? path.posix.dirname(name) : start.root;
    const cache = ts.createModuleResolutionCache(directory, (file) => file, options);
    const host = {
      ...directories,
      readFile,
      fileExists,
      realpath,
      getCurrentDirectory: () => directory,
      getCompilationSettings: () => options,
      getDefaultLibFileName: (chosen) => `${libraries}/${ts.getDefaultLibFileName(chosen)}`,
      getScriptFileNames: () => [...new Set([...this.roots, ...this.added])],
      getProjectVersion: () => String(this.version),
      getScriptVersion: () => "0",
      getScriptSnapshot: (file) => {
        const text = readFile(file);
        return text === undefined ? undefined : ts.ScriptSnapshot.fromString(text);
      },
      // A package standing in for one of TypeScript's own `lib` files is looked
      // for only when the configuration asks, as TypeScript does from 6 on.
      resolveLibrary: options.libReplacement
        ? undefined
        : () => ({ resolvedModule: undefined, failedLookupLocations: [] }),
      resolveModuleNameLiterals: (names, importer, redirected, settings, source) =>
        names.map((literal) => {
          const mode = ts.getModeForUsageLocation(source, literal, settings);
          const resolve = (specifier) =>
            ts.resolveModuleName(specifier, importer, settings, host, cache, redirected, mode);
          const found = resolve(literal.text);
          if (found.resolvedModule) return found;
          // An ES module names its files in full, so TypeScript adds nothing to
          // a component's name; `.js` is what names a TypeScript file there.
          const component = start.components.some((end) => literal.text.endsWith(end));
          return component ? resolve(`${literal.text}.js`) : found;
        }),
    };
    this.service = ts.createLanguageService(host, {
      ...documents,
      releaseDocumentWithKey: (...file) => this.drop(file),
    });
    if (start.plugins) this.decorate(host, plugins, directory);
    this.transforms = start.transformers
      ? plugins.filter((entry) => entry.transform && entry.transformProgram)
      : [];
    this.host = host;
    this.directory = directory;
  }

  /** Let the language-service plugins of the configuration wrap the service. */
  decorate(host, plugins, directory) {
    const logger = {
      info() {},
      msg() {},
      close() {},
      hasLevel: () => false,
      loggingEnabled: () => false,
      perftrc() {},
      startGroup() {},
      endGroup() {},
      getLogFileName: () => undefined,
    };
    for (const config of plugins) {
      if (typeof config.name !== "string") continue;
      const factory = projectCode(config.name, directory);
      const project = {
        projectService: { logger },
        getCompilerOptions: () => this.options,
        getCurrentDirectory: () => directory,
        getProjectName: () => directory,
        getLanguageService: () => this.service,
        fileExists,
        readFile,
      };
      this.service = factory({ typescript: ts }).create({
        config,
        project,
        languageService: this.service,
        languageServiceHost: host,
        serverHost: { ...ts.sys, readFile, fileExists },
      });
    }
  }

  /** The program of the configuration's files, with the file `extra` if named. */
  program(extra) {
    let program = this.programs.get(extra);
    if (!program) {
      this.added = extra === null ? [] : [extra];
      this.version += 1;
      program = this.service.getProgram();
      for (const { transform, ...config } of this.transforms) {
        const apply = projectCode(transform, this.directory);
        program = apply(program, this.host, config, { ts }) ?? program;
      }
    }
    // The last one used is the last to go.
    this.programs.delete(extra);
    this.programs.set(extra, program);
    const others = [...this.programs.keys()].filter((key) => key !== null);
    const gone = others.slice(0, -KEPT);
    for (const old of gone) this.programs.delete(old);
    if (gone.length > 0) this.release();
    return program;
  }

  /**
   * The service releases a file its newest program does not use. A program kept
   * may still use it, so one hold on the file stays until `release` ends it.
   */
  drop(file) {
    const id = file.join("\n");
    if (this.dropped.has(id)) documents.releaseDocumentWithKey(...file);
    else this.dropped.set(id, file);
  }

  /** Let go of the dropped files that no program kept uses. */
  release() {
    const kept = [...this.programs.values()];
    for (const [id, file] of this.dropped) {
      if (kept.some((program) => program.getSourceFileByPath(file[0]))) continue;
      this.dropped.delete(id);
      documents.releaseDocumentWithKey(...file);
    }
  }

  /** Which of `files` are in the program without being added to it. */
  holds(files) {
    if (this.roots.size === 0) return files.map(() => false);
    const program = this.program(null);
    return files.map((file) => program.getSourceFile(file) !== undefined);
  }
}

/** The innermost node holding the character at `position`. */
function nodeAt(source, position) {
  let node = source;
  for (;;) {
    const holds = (child) => child.getStart(source) <= position && position < child.end;
    const child = ts.forEachChild(node, (child) => (holds(child) ? child : undefined));
    if (!child) return node;
    node = child;
  }
}

/** Whether something can be said about the type of `node` itself. */
const isNamed = (node) =>
  ts.isIdentifier(node) ||
  ts.isPrivateIdentifier(node) ||
  ts.isLiteralExpression(node) ||
  ts.isTemplateExpression(node) ||
  [ts.SyntaxKind.ThisKeyword, ts.SyntaxKind.SuperKeyword].includes(node.kind);

/** Whether `operator` gives what is left of it the value on its right. */
const assigns = (operator) =>
  [
    ts.SyntaxKind.EqualsToken,
    ts.SyntaxKind.BarBarEqualsToken,
    ts.SyntaxKind.AmpersandAmpersandEqualsToken,
    ts.SyntaxKind.QuestionQuestionEqualsToken,
  ].includes(operator.kind);

/** The name `declaration` declares, or that of what it is the value of. */
function nameOf(declaration) {
  const { parent } = declaration;
  const operand =
    (ts.isFunctionExpression(declaration) ||
      ts.isArrowFunction(declaration) ||
      ts.isClassExpression(declaration)) &&
    ts.isBinaryExpression(parent);
  // TypeScript takes what is left of any operator for the name, as `ready` in
  // `ready && function () {}`.
  return operand && !assigns(parent.operatorToken)
    ? declaration.name
    : ts.getNameOfDeclaration(declaration);
}

function describe(checker, declaration) {
  const source = declaration.getSourceFile();
  const range = (node) => [node.getStart(source), node.end];
  if (ts.isSourceFile(declaration)) {
    return { file: source.fileName, range: [0, source.end], name: [0, 0], exact: false };
  }
  const name = nameOf(declaration);
  return {
    file: source.fileName,
    range: range(declaration),
    name: range(name ?? declaration),
    exact:
      isOwnName(name) &&
      !isDeclaredAgain(checker, name) &&
      !fillsProperty(checker, name) &&
      !isInherited(checker, name),
  };
}

/** Whether `name` has another declaration, as that of an overload does. */
function isDeclaredAgain(checker, name) {
  return (checker.getSymbolAtLocation(name)?.declarations?.length ?? 0) > 1;
}

/**
 * Whether `name` is an identifier that names one declaration and nothing else.
 *
 * What it names is what it is a part of: a function without a name of its own
 * is called by the name it is assigned to.
 */
function isOwnName(name) {
  if (!name || !(ts.isIdentifier(name) || ts.isPrivateIdentifier(name))) return false;
  const declaration = name.parent;
  if (isGivenName(name, declaration)) return false;
  if (ts.isShorthandPropertyAssignment(declaration) || ts.isExportAssignment(declaration)) {
    return false;
  }
  // `constructor(readonly title)` declares a parameter and a property.
  if (ts.isParameterPropertyDeclaration(declaration, declaration.parent)) return false;
  if (ts.isImportSpecifier(declaration) || ts.isExportSpecifier(declaration)) {
    return declaration.propertyName !== undefined;
  }
  // `{ title }` names a property as well, `{ ...rest }` and `[first]` do not.
  return !(
    ts.isBindingElement(declaration) &&
    ts.isObjectBindingPattern(declaration.parent) &&
    !declaration.propertyName &&
    !declaration.dotDotDotToken
  );
}

/**
 * Whether `name`, a key of an object literal, can be that of a property a type
 * asks for there, as `value` in the descriptor of a property.
 */
function fillsProperty(checker, name) {
  const element = name.parent;
  const key = keyText(name);
  if (key === undefined || element.name !== name) return false;
  const expected = checker.getContextualType(element.parent);
  const properties = (expected ? propertiesOf(checker, expected, key) : []).filter(
    (property) => !isMissing(checker, property),
  );
  // One of a mapped type has no declaration.
  if (properties.some((property) => !property.declarations?.length)) return true;
  const others = properties
    .flatMap((property) => property.declarations)
    .filter((declaration) => declaration !== element);
  const passed = passedTo(checker, element.parent);
  if (!passed) return others.length > 0 || isAskedElsewhere(checker, element.parent);
  // What is inferred from the call has the properties of the literals in it.
  const inferred = (declaration) =>
    ts.isObjectLiteralElementLike(declaration) &&
    ts.findAncestor(declaration, (node) => node === passed.call);
  return (
    !others.every(inferred) ||
    passed.open ||
    passed.types.some((type) => propertiesOf(checker, type, key).length > 0) ||
    isAskedElsewhere(checker, element.parent)
  );
}

/**
 * Whether `name`, that of a member, can be that of one that is declared elsewhere
 * as well: in a type that the class or the interface around it extends or
 * implements, in another declaration of that class or interface, or in another
 * part of the intersection that the type literal around it is in.
 */
function isInherited(checker, name) {
  const member = name.parent;
  if (member.name !== name || !ts.isIdentifier(name)) return false;
  if (!ts.isClassElement(member) && !ts.isTypeElement(member)) return false;
  const around = member.parent;
  if (ts.isTypeLiteralNode(around)) {
    return partsBeside(around).some((node) => mayDeclare(checker, node, name));
  }
  if (!ts.isClassLike(around) && !ts.isInterfaceDeclaration(around)) return false;
  const clauses = around.heritageClauses ?? [];
  const isStatic = ts.getCombinedModifierFlags(member) & ts.ModifierFlags.Static;
  // The class that is extended has the static members, its type the others.
  const declaring = isStatic
    ? clauses
        .filter((clause) => clause.token === ts.SyntaxKind.ExtendsKeyword)
        .flatMap((clause) => clause.types.map((type) => type.expression))
    : [
        ...clauses.flatMap((clause) => clause.types),
        ...ts.getJSDocImplementsTags(around).map((tag) => tag.class),
      ];
  if (declaring.some((node) => mayDeclare(checker, node, name))) return true;
  if (isStatic) return false;
  // What the others extend is not looked at.
  const declarations = checker.getTypeAtLocation(around).symbol?.declarations ?? [];
  const types = declarations.filter(
    (node) => ts.isClassLike(node) || ts.isInterfaceDeclaration(node),
  );
  return types.length > 1;
}

/** Whether a value of the type `node` stands for can have a member `name`. */
function mayDeclare(checker, node, name) {
  const type = checker.getTypeAtLocation(node);
  // Nobody knows what is in some, or all that is in a type parameter. Keys such
  // as `data-${string}` are no more than they say.
  if (type.flags & (ts.TypeFlags.Any | ts.TypeFlags.Unknown)) return true;
  const computed = membersOf(type).flatMap((type) => computedParts(checker, type));
  if (computed.some((type) => checker.getBaseConstraintOfType(type) !== type)) return true;
  const declares = (type) => checker.getPropertyOfType(type, name.text) !== undefined;
  return choices(checker, type).some(declares);
}

/**
 * The other parts of the intersections that the type `node` is a part of, or a
 * choice of one, or what one is made from as in `Readonly<{ part: 1 }>`.
 */
function partsBeside(node) {
  const beside = [];
  for (;;) {
    const { parent } = node;
    if (ts.isIntersectionTypeNode(parent)) {
      beside.push(...parent.types.filter((part) => part !== node));
    } else if (
      !ts.isUnionTypeNode(parent) &&
      !ts.isParenthesizedTypeNode(parent) &&
      !ts.isTypeReferenceNode(parent)
    ) {
      return beside;
    }
    node = parent;
  }
}

/**
 * Whether a type may ask something of `literal` in a place the compiler expects
 * nothing of it for, as `need` does in `need((() => ({ ready }))())`. Which part
 * of the type would be for the literal is not known there.
 */
function isAskedElsewhere(checker, literal) {
  for (let node = takenFrom(literal); node; node = takenFrom(node)) {
    if (node === HELD || isHandedOn(checker, node)) return true;
    const passed = passedTo(checker, node);
    if (passed?.open) return true;
    const types = passed ? passed.types : [checker.getContextualType(node) ?? []].flat();
    if (types.flatMap(membersOf).some((type) => asks(checker, type))) return true;
  }
  return false;
}

/** Instead of an expression: something the compiler does not name asks. */
const HELD = Symbol("held");

/**
 * The innermost expression that has its value from a part of `node`, or from
 * calling it, and not from all of it: `[node][0]`, `[...node]`,
 * `(() => node)()`, `((it) => it)(node)`, a class with a `node` in it, a
 * function where `node` is the default of a parameter.
 */
function takenFrom(node) {
  let taken = false;
  for (;;) {
    const { parent } = node;
    if (isHeld(node)) return HELD;
    // A name keeps what a statement has, unless the function returns it.
    if (!parent || ts.isBlock(parent)) return;
    if (ts.isReturnStatement(parent) || ts.isYieldExpression(parent)) {
      node = ts.findAncestor(parent, ts.isFunctionLike);
      if (!node) return;
      continue;
    }
    taken ||=
      ts.isClassExpression(parent) ||
      ts.isSpreadElement(parent) ||
      ts.isSpreadElement(node) ||
      ts.isParameter(node) ||
      (ts.isTaggedTemplateExpression(parent) && parent.tag === node) ||
      ((ts.isPropertyAccessExpression(parent) || ts.isElementAccessExpression(parent)) &&
        parent.expression === node) ||
      ((ts.isCallExpression(parent) || ts.isNewExpression(parent)) &&
        (parent.expression === node || writtenOut(parent.expression)));
    node = parent;
    if (taken && ts.isExpression(node)) return node;
  }
}

/**
 * Whether something beside `node` says what it has to be, and the compiler
 * expects nothing of it for that: the parameters that arguments are spread over,
 * the variable a loop assigns to, what a class extends or implements, and the
 * overloads of a function.
 */
function isHeld(node) {
  const { parent } = node;
  if (!parent) return false;
  if (ts.isSpreadElement(node)) return !ts.isArrayLiteralExpression(parent);
  if (ts.isForOfStatement(parent) && parent.expression === node) {
    return !ts.isVariableDeclarationList(parent.initializer);
  }
  const member =
    ts.isPropertyDeclaration(node) || ts.isGetAccessor(node) || ts.isMethodDeclaration(node);
  if (member) {
    // In JavaScript a comment says what a class implements.
    const { length } = [...(parent.heritageClauses ?? []), ...ts.getJSDocImplementsTags(parent)];
    if (length > 0) return true;
  }
  if (!ts.isFunctionDeclaration(node) && !ts.isMethodDeclaration(node)) return false;
  const beside = parent.statements ?? parent.members;
  const before = beside?.[beside.indexOf(node) - 1];
  return (
    before?.kind === node.kind && !before.body && before.name?.getText() === node.name?.getText()
  );
}

/**
 * Whether `node` is a call of a member that hands what it is a member of to
 * something that asks for more than any value, as in `[value].forEach(need)`.
 */
function isHandedOn(checker, node) {
  if (!ts.isCallExpression(node) || writtenOut(node.expression)) return false;
  return node.arguments
    .flatMap((argument) => {
      const written = writtenOut(argument);
      if (written) {
        return written.parameters
          .filter((parameter) => ts.getEffectiveTypeAnnotationNode(parameter))
          .map((parameter) => checker.getTypeAtLocation(parameter));
      }
      const value = ts.isSpreadElement(argument) ? argument.expression : argument;
      return membersOf(checker.getTypeAtLocation(value)).flatMap((type) => {
        const calls = checker.getSignaturesOfType(type, ts.SignatureKind.Call);
        if (!calls.length) return type;
        return calls.flatMap((call) =>
          call.parameters.map((_, index) => checker.getParameterType(call, index)),
        );
      });
    })
    .flatMap(membersOf)
    .some((type) => asks(checker, type));
}

/** The function that `callee` is, if it is written out there. */
function writtenOut(callee) {
  while (ts.isParenthesizedExpression(callee)) callee = callee.expression;
  return ts.isArrowFunction(callee) || ts.isFunctionExpression(callee) ? callee : undefined;
}

/** Whether `type`, which is no union, says anything of the objects it is for. */
function asks(checker, type) {
  const { AnyOrUnknown, NonPrimitive, Object, Primitive, TypeParameter } = ts.TypeFlags;
  if (type.flags & TypeParameter) {
    const known = checker.getBaseConstraintOfType(type);
    return known !== undefined && membersOf(known).some((type) => asks(checker, type));
  }
  if (type.flags & (AnyOrUnknown | Primitive)) return false;
  return (
    !(type.flags & (NonPrimitive | Object)) ||
    checker.getPropertiesOfType(type).length > 0 ||
    checker.getIndexInfosOfType(type).length > 0 ||
    checker.getSignaturesOfType(type, ts.SignatureKind.Call).length > 0 ||
    checker.getSignaturesOfType(type, ts.SignatureKind.Construct).length > 0
  );
}

/** Whether `property` is only what an object literal lacks and one beside it has. */
function isMissing(checker, property) {
  return (
    property.flags & ts.SymbolFlags.Optional &&
    checker.getTypeOfSymbol(property).flags & ts.TypeFlags.Undefined &&
    property.declarations?.every(ts.isObjectLiteralElementLike)
  );
}

/** The name of the property that `name`, a key of an object literal, stands for. */
function keyText(name) {
  if (!name || !ts.isObjectLiteralElementLike(name.parent)) return;
  if (!ts.isObjectLiteralExpression(name.parent.parent)) return;
  return ts.isIdentifier(name) || ts.isStringLiteralLike(name) ? name.text : undefined;
}

/** The properties called `name` of the objects a value of `type` can be. */
function propertiesOf(checker, type, name) {
  return choices(checker, type)
    .filter((type) => isMadeByLiteral(checker, type))
    .flatMap((type) => checker.getPropertyOfType(type, name) ?? []);
}

/** Whether an object literal can make a value of `type`. */
function isMadeByLiteral(checker, type) {
  return (
    !(type.flags & ts.TypeFlags.Primitive) &&
    !checker.isArrayLikeType(type) &&
    !checker.getSignaturesOfType(type, ts.SignatureKind.Call).length
  );
}

/** The types a value of `type` has one of, at the least. */
function choices(checker, type) {
  const known = checker.getNonNullableType(checker.getBaseConstraintOfType(type) ?? type);
  return known.isUnion() ? known.types : [known];
}

/**
 * What the generic function that `literal` is passed to declares for it, before
 * anything is inferred from the call: the types, and whether there can be more
 * to them than can be seen.
 */
function passedTo(checker, literal) {
  const passed = argumentOf(literal);
  if (!passed || passed.call.typeArguments) return;
  const used = checker.getResolvedSignature(passed.call);
  const generic = used?.target;
  if (!generic?.typeParameters?.length) return;
  let open = passed.index === undefined;
  let types = open ? [] : [checker.getParameterType(generic, passed.index)];
  const parameters = new Set();
  const look = () => {
    open ||= types.some((type) => isOpen(checker, type));
    for (const type of types.flatMap(membersOf)) {
      // Those of `[...T]` are not to be seen in what it has as elements.
      const list = checker.isArrayLikeType(type) && type.objectFlags & ts.ObjectFlags.Reference;
      for (const part of list ? checker.getTypeArguments(type) : [type]) {
        if (part.flags & ts.TypeFlags.TypeParameter) parameters.add(part);
      }
    }
  };
  look();
  for (const step of passed.steps) {
    const values = types.flatMap((type) => choices(checker, type));
    open ||= values.some((type) => hides(checker, type, step));
    types = [...new Set(values.flatMap((type) => partOf(checker, type, step)))];
    look();
  }
  open ||= parameters.size > 0 && isGivenElsewhere(checker, literal, passed, generic, parameters);
  return { call: passed.call, types, open };
}

/**
 * Whether more than `literal` says what `parameters` of `signature` stand for
 * in the call `passed`: another argument, another part of the same one, what the
 * call is of a member of, or what the result is for.
 */
function isGivenElsewhere(checker, literal, passed, signature, parameters) {
  const wanted = checker.getContextualType(passed.call);
  if (wanted && !(wanted.flags & ts.TypeFlags.AnyOrUnknown)) return true;
  const { thisParameter } = signature;
  const says = (type) => mentions(checker, type, parameters);
  if (thisParameter && says(checker.getTypeOfSymbol(thisParameter))) return true;
  return passed.call.arguments.some((argument, index) => {
    const declared = checker.getParameterType(signature, index);
    if (index !== passed.index) {
      return says(declared) && (isOpen(checker, declared) || !isPrimitive(checker, argument));
    }
    const way = new Set();
    for (let node = literal; node !== passed.call; node = node.parent) way.add(node);
    return isGivenBeside(checker, argument, [declared], { literal, way, says, parameters });
  });
}

/**
 * Whether something beside `at.literal`, which `at.way` leads to, can say what
 * `at.parameters` stand for, as `need` does in
 * `store({ state: { ready }, view: need })`. `node` is an argument or a part of
 * one, and the generic function declares `types` for it. What is declared with
 * one of the parameters counts, unless its value cannot say anything of them.
 * `united` is a part that makes one value with a part on the way.
 */
function isGivenBeside(checker, node, types, at, united = false) {
  if (node === at.literal) return false;
  if (types.length > MENTIONED) return true;
  if (ts.isParenthesizedExpression(node) && !ts.isJSDocTypeAssertion(node)) {
    return isGivenBeside(checker, node.expression, types, at, united);
  }
  const onWay = at.way.has(node) || (united && ts.isObjectLiteralExpression(node));
  if (!onWay) {
    if (types.some((type) => isOpen(checker, type))) return true;
    if (isPrimitive(checker, node) || !types.some(at.says)) return false;
  }
  const values = [...new Set(types.flatMap((type) => choices(checker, type)))];
  const same = (part) => isGivenBeside(checker, part, types, at, onWay);
  // What is in a value of a type parameter is only inferred, but another value
  // of it has to be the same.
  const rest = types.flatMap(membersOf).filter((type) => !at.parameters.has(type));
  const inferred = rest.length < types.flatMap(membersOf).length;
  const inside = (part, step) => {
    const parts = new Set(values.flatMap((type) => partOf(checker, type, step)));
    if (parts.size) {
      const apart =
        "name" in step || (step.element && values.some((type) => isTuple(checker, type)));
      return isGivenBeside(checker, part, [...parts], at, onWay && !apart);
    }
    return !onWay || !(at.way.has(part) || inferred || isPrimitive(checker, part));
  };
  if (ts.isObjectLiteralExpression(node)) {
    const own = node.properties.findIndex(
      (element) => at.way.has(element) && !ts.isSpreadAssignment(element),
    );
    return node.properties.some((element, index) => {
      if (ts.isSpreadAssignment(element)) {
        // The property on the way takes the place of one from there.
        if (inferred && index < own && !hasPartFor(checker, element.expression, rest)) return false;
        return same(element.expression);
      }
      const value = ts.isPropertyAssignment(element) ? element.initializer : element;
      return inside(value, { name: keyText(element.name) });
    });
  }
  if (ts.isArrayLiteralExpression(node)) {
    return node.elements.some((element) =>
      ts.isSpreadElement(element) ? same(element.expression) : inside(element, { element: true }),
    );
  }
  if (isPlainFunction(node)) {
    if (ts.isGetAccessor(node)) return returnedBy(node).some(same);
    return (
      node.parameters.some(
        (parameter, index) =>
          (parameter.initializer || ts.getEffectiveTypeAnnotationNode(parameter)) &&
          inside(parameter, { parameter: index }),
      ) || returnedBy(node).some((value) => inside(value, { result: true }))
    );
  }
  if (onWay && ts.isConditionalExpression(node)) return same(node.whenTrue) || same(node.whenFalse);
  if (onWay && ts.isBinaryExpression(node)) {
    const { AmpersandAmpersandToken, CommaToken } = ts.SyntaxKind;
    // What these two leave of the left side is no object.
    const right = [AmpersandAmpersandToken, CommaToken].includes(node.operatorToken.kind);
    return (!right && same(node.left)) || same(node.right);
  }
  if (onWay && !ts.isFunctionLike(node)) return same(node.expression);
  return types.some(at.says);
}

/** Whether the value of `node` can have a part that one of `types` declares. */
function hasPartFor(checker, node, types) {
  const { Object, Primitive } = ts.TypeFlags;
  if (!types.length) return false;
  return membersOf(checker.getTypeAtLocation(node)).some((given) => {
    if (given.flags & Primitive) return false;
    const properties = checker.getPropertiesOfType(given);
    if (!(given.flags & Object) || properties.length > MENTIONED) return true;
    return properties.some(({ name }) =>
      types.some((type) => [partOf(checker, type, { name })].flat().length),
    );
  });
}

/**
 * Whether `node` is a function whose parameters and returned values say all
 * there is to its type.
 */
function isPlainFunction(node) {
  return (
    (ts.isArrowFunction(node) ||
      ts.isFunctionExpression(node) ||
      ts.isMethodDeclaration(node) ||
      ts.isGetAccessor(node)) &&
    !node.asteriskToken &&
    !ts.getEffectiveTypeParameterDeclarations(node).length &&
    !ts.getEffectiveReturnTypeNode(node) &&
    !ts.getJSDocThisTag(node) &&
    !node.parameters.some((parameter) => parameter.name.getText() === "this")
  );
}

/**
 * Whether `type` has one of `parameters` in it or in what its own type
 * parameters extend. It counts as if it had one if it is too large to tell.
 * `ThisType` is left out: nothing is inferred from what is passed for it.
 */
function mentions(checker, type, parameters) {
  const { Instantiable, Object, TypeParameter } = ts.TypeFlags;
  const { Anonymous, Mapped, Reference } = ts.ObjectFlags;
  const seen = new Set([type]);
  for (const type of seen) {
    if (parameters.has(type) || seen.size > MENTIONED) return true;
    const parts = [];
    if (type.isUnionOrIntersection()) parts.push(...type.types);
    else if (type.flags & TypeParameter) {
      // This finds out what `constraint` is.
      checker.getBaseConstraintOfType(type);
      if (type.constraint?.flags) parts.push(type.constraint);
    } else if (type.flags & Instantiable) return true;
    else if (!(type.flags & Object)) continue;
    else if (type.objectFlags & Reference) {
      const marker = type.symbol?.escapedName === "ThisType";
      if (marker && !checker.getPropertiesOfType(type).length) continue;
      parts.push(...checker.getTypeArguments(type));
    } else if (type.objectFlags & (Anonymous | Mapped)) {
      if (isOpen(checker, type)) return true;
      for (const kind of [ts.SignatureKind.Call, ts.SignatureKind.Construct]) {
        for (const call of checker.getSignaturesOfType(type, kind)) {
          const { thisParameter } = call;
          if (thisParameter) parts.push(checker.getTypeOfSymbol(thisParameter));
          parts.push(call.getReturnType());
          const said = checker.getTypePredicateOfSignature(call);
          if (said?.type) parts.push(said.type);
          parts.push(...call.parameters.map((_, index) => checker.getParameterType(call, index)));
        }
      }
      parts.push(...checker.getIndexInfosOfType(type).map((index) => index.type));
      parts.push(...checker.getPropertiesOfType(type).map((of) => checker.getTypeOfSymbol(of)));
    }
    for (const part of parts) seen.add(part);
  }
  return false;
}

/** How many types are looked at to find a type parameter in one. */
const MENTIONED = 100;

/** Whether each element of a value of `type` has a type of its own. */
function isTuple(checker, type) {
  return checker.isArrayLikeType(type) && !checker.isArrayType(type);
}

/** What the function `node` returns, as it is written there. */
function returnedBy(node) {
  if (!node.body || !ts.isBlock(node.body)) return node.body ? [node.body] : [];
  const found = [];
  const visit = (part) => {
    if (ts.isReturnStatement(part)) found.push(...(part.expression ? [part.expression] : []));
    else if (!ts.isFunctionLike(part)) ts.forEachChild(part, visit);
  };
  visit(node.body);
  return found;
}

/** Whether `node` has a value that is no object. */
function isPrimitive(checker, node) {
  return (checker.getTypeAtLocation(node).flags & ts.TypeFlags.Primitive) !== 0;
}

/**
 * The call that `literal` is an argument of or a part of one, the argument's
 * index if that is known, and the way from there to the literal.
 */
function argumentOf(literal) {
  const steps = [];
  let node = literal;
  for (;;) {
    const { parent } = node;
    if (
      ts.isParenthesizedExpression(parent) ||
      ts.isConditionalExpression(parent) ||
      ts.isBinaryExpression(parent) ||
      ts.isAssertionExpression(parent) ||
      ts.isSatisfiesExpression(parent) ||
      ts.isNonNullExpression(parent) ||
      ts.isAwaitExpression(parent)
    ) {
      node = parent;
    } else if (
      ts.isSpreadAssignment(parent) ||
      (ts.isSpreadElement(parent) && ts.isArrayLiteralExpression(parent.parent))
    ) {
      node = parent.parent;
    } else if (ts.isPropertyAssignment(parent)) {
      steps.push({ name: keyText(parent.name) });
      node = parent.parent;
    } else if (ts.isArrayLiteralExpression(parent)) {
      steps.push({ element: true });
      node = parent;
    } else if (
      ts.isReturnStatement(parent) ||
      ts.isYieldExpression(parent) ||
      (ts.isArrowFunction(parent) && parent.body === node)
    ) {
      node = ts.findAncestor(parent, ts.isFunctionLike);
      if (!node) return;
      if (node.asteriskToken) steps.push({ iterated: true });
      else if (!ts.isGetAccessor(node)) steps.push({ result: true });
      if (ts.isMethodDeclaration(node) || ts.isGetAccessor(node)) {
        if (!ts.isObjectLiteralExpression(node.parent)) return;
        steps.push({ name: keyText(node.name) });
        node = node.parent;
      }
    } else break;
  }
  const spread = ts.isSpreadElement(node.parent);
  const call = spread ? node.parent.parent : node.parent;
  if (!ts.isCallExpression(call) && !ts.isNewExpression(call)) {
    const other = elementOrTagOf(call);
    return other && { call: other, index: undefined, steps: [] };
  }
  const index = (call.arguments ?? []).indexOf(spread ? node.parent : node);
  if (index < 0) return;
  const known = !call.arguments.slice(0, index + 1).some(ts.isSpreadElement);
  return { call, index: known ? index : undefined, steps: steps.reverse() };
}

/** The JSX element or the tagged template that `node` holds a value for. */
function elementOrTagOf(node) {
  if (ts.isTemplateSpan(node)) {
    const tagged = node.parent.parent;
    return ts.isTaggedTemplateExpression(tagged) ? tagged : undefined;
  }
  if (ts.isJsxExpression(node) && ts.isJsxElement(node.parent)) return node.parent.openingElement;
  const attribute = ts.isJsxExpression(node) ? node.parent : node;
  if (ts.isJsxAttribute(attribute) || ts.isJsxSpreadAttribute(attribute)) {
    return attribute.parent.parent;
  }
}

/** The types of what `step` leads to from a value of `type`. */
function partOf(checker, type, step) {
  if (step.iterated) return [];
  if (step.element) return checker.getIndexTypeOfType(type, ts.IndexKind.Number) ?? [];
  if (step.parameter !== undefined) {
    return checker
      .getSignaturesOfType(type, ts.SignatureKind.Call)
      .map((call) => checker.getParameterType(call, step.parameter));
  }
  if (step.result) {
    return checker
      .getSignaturesOfType(type, ts.SignatureKind.Call)
      .flatMap((call) => membersOf(call.getReturnType()))
      .flatMap((type) => [type, ...awaited(checker, type)]);
  }
  const property = step.name !== undefined && checker.getPropertyOfType(type, step.name);
  if (property) return checker.getTypeOfSymbol(property);
  return checker.getIndexTypeOfType(type, ts.IndexKind.String) ?? [];
}

/** The types that a promise of `type` is one of. */
function awaited(checker, type) {
  if (type.flags & ts.TypeFlags.Instantiable) return [];
  const { Conditional } = ts.TypeFlags;
  // What a type parameter is awaited as is a type computed from it.
  return membersOf(checker.getAwaitedType(type) ?? type).map((type) =>
    type.flags & Conditional ? type.checkType : type,
  );
}

/** Whether `step` can lead to more from a value of `type` than is known. */
function hides(checker, type, step) {
  if (step.iterated) return true;
  if (step.result || step.parameter !== undefined) return false;
  if ([partOf(checker, type, step)].flat().length) return false;
  if (!isMadeByLiteral(checker, type)) return false;
  return (
    checker.getIndexInfosOfType(type).length > 0 ||
    (step.name === undefined && checker.getPropertiesOfType(type).length > 0)
  );
}

/**
 * Whether what can be passed for `type` depends on what is inferred, as the
 * defaults do that belong to some props.
 */
function isOpen(checker, type) {
  const computed = (type) => isComputed(checker, type);
  return membersOf(type).some((type) => {
    if (!(type.flags & ts.TypeFlags.TypeParameter)) return computed(type);
    // This finds out what `constraint` is.
    checker.getBaseConstraintOfType(type);
    const { constraint } = type;
    return constraint?.flags && membersOf(constraint).some(computed);
  });
}

/** Whether `type` is another one for each type argument, or has other keys. */
function isComputed(checker, type) {
  return computedParts(checker, type).length > 0;
}

/** What makes `type` computed: it is that itself, or some of its keys are. */
function computedParts(checker, type) {
  const isMapped = type.objectFlags & ts.ObjectFlags.Mapped;
  // Its keys are known once it is asked for one.
  if (isMapped) checker.getPropertiesOfType(type);
  const parts = isMapped ? membersOf(type.constraintType ?? type) : [type];
  return parts.filter((part) => part.flags & ts.TypeFlags.Instantiable);
}

/** The types that `type` is made of. */
function membersOf(type) {
  return type.isUnionOrIntersection() ? type.types.flatMap(membersOf) : [type];
}

/** Whether `name` is one that the language gives and nobody can change. */
function isGivenName(name, declaration) {
  switch (name.text) {
    case "this":
      return ts.isParameter(declaration);
    case "global":
      return ts.isModuleDeclaration(declaration);
    case "default":
      return (
        ts.isExportSpecifier(declaration) ||
        ts.isNamespaceExport(declaration) ||
        ts.isPropertyAccessExpression(declaration)
      );
    case "prototype":
    case "__esModule":
      return ts.isPropertyAccessExpression(declaration);
    case "__proto__":
      return ts.isPropertyAssignment(declaration);
    // Both names of `module.exports`.
    case "module":
    case "exports":
      return (
        ts.isPropertyAccessExpression(declaration) &&
        ts.isIdentifier(declaration.expression) &&
        declaration.expression.text === "module" &&
        declaration.name.text === "exports"
      );
    default:
      return false;
  }
}

/** The symbol an import stands for in the end, if that can be found. */
function followed(checker, symbol) {
  if (!symbol || !(symbol.flags & ts.SymbolFlags.Alias)) return symbol;
  const target = checker.getAliasedSymbol(symbol);
  return target.declarations?.length ? target : symbol;
}

function declarations(checker, symbol) {
  return (followed(checker, symbol)?.declarations ?? []).map((declaration) => {
    const found = describe(checker, declaration);
    // `{ count }` declares a property that is another name for `count`.
    if (ts.isShorthandPropertyAssignment(declaration)) {
      const value = checker.getShorthandAssignmentValueSymbol(declaration);
      const declared = followed(checker, value)?.declarations ?? [];
      found.value = declared.map((declaration) => describe(checker, declaration));
    }
    return found;
  });
}

/** The property an object literal's key fills in the type expected of it. */
function expectedProperty(checker, node) {
  const element = node.parent;
  if (!element || element.name !== node || !ts.isObjectLiteralElementLike(element)) return;
  const type = checker.getContextualType(element.parent);
  const name = keyText(node);
  if (!type || name === undefined) return;
  const property = checker.getPropertyOfType(checker.getNonNullableType(type), name);
  return property?.declarations?.length ? property : undefined;
}

/**
 * Whether `symbol` is the member that is assigned to `node` here. TypeScript
 * takes the `exports` of `exports.title = …` for `title`.
 */
function isObjectOf(node, symbol) {
  const member = node.parent;
  if (!member || !ts.isPropertyAccessExpression(member) || member.expression !== node) return false;
  return (symbol?.declarations ?? []).some(
    (declaration) => declaration === member || declaration === member.parent,
  );
}

function definitions(checker, node) {
  const expected = expectedProperty(checker, node);
  const symbol = expected ?? checker.getSymbolAtLocation(node);
  const found = declarations(checker, symbol);
  const member = expected
    ? { type: checker.getContextualType(node.parent.parent), name: keyText(node) }
    : memberOf(checker, node);
  if (isObjectOf(node, symbol) || (member && isUndeclaredIn(checker, member))) {
    for (const declared of found) declared.exact = false;
  }
  return found;
}

/** What `node` names a member of, and the name. */
function memberOf(checker, node) {
  if (!ts.isIdentifier(node) && !ts.isStringLiteralLike(node)) return;
  const { parent } = node;
  const owner =
    (ts.isPropertyAccessExpression(parent) && parent.name === node && parent.expression) ||
    (ts.isElementAccessExpression(parent) &&
      parent.argumentExpression === node &&
      parent.expression) ||
    (ts.isQualifiedName(parent) && parent.right === node && parent.left) ||
    (ts.isBindingElement(parent) && parent.propertyName === node && parent.parent) ||
    (ts.isLiteralTypeNode(parent) &&
      ts.isIndexedAccessTypeNode(parent.parent) &&
      parent.parent.indexType === parent &&
      parent.parent.objectType);
  return owner ? { type: checker.getTypeAtLocation(owner), name: node.text } : undefined;
}

/**
 * Whether a value of `type` can have its member `name` from a type that has no
 * declaration of it: a mapped type, one with any key, a type parameter.
 */
function isUndeclaredIn(checker, { type, name }) {
  if (!type) return false;
  const parts = membersOf(type);
  const computed = parts
    .filter((part) => !hasKeysOfAnother(checker, part))
    .flatMap((part) => computedParts(checker, part));
  if (parts.length > 1 && computed.some((part) => checker.getBaseConstraintOfType(part) !== part)) {
    return true;
  }
  return choices(checker, type).some((choice) => {
    if (!checker.getPropertyOfType(choice, name)) {
      return checker.getIndexInfosOfType(choice).length > 0;
    }
    return membersOf(choice).some((part) => {
      const property = checker.getPropertyOfType(part, name);
      return property && !property.declarations?.length && !hasKeysOfAnother(checker, part);
    });
  });
}

/**
 * Whether `type` maps the keys of another one and says nothing more of that one, as
 * the `{ [K in Keys]: boolean }` with `Keys extends keyof T` that Vue adds to props.
 * With defaults it asks there whether `K` has one, and gives a `boolean` either way.
 * TypeScript itself names the declarations of `T` for one such as `Pick<T, Keys>`.
 */
function hasKeysOfAnother(checker, type) {
  const mapped = type.declaration;
  if (!mapped || !ts.isMappedTypeNode(mapped) || !mapped.type || mapped.nameType) return false;
  const keys = checker.getTypeFromTypeNode(mapped.typeParameter.constraint);
  const [parameter] = keys.symbol?.declarations ?? [];
  if (!parameter || !ts.isTypeParameterDeclaration(parameter) || !parameter.constraint)
    return false;
  const { Index, Instantiable, Conditional } = ts.TypeFlags;
  if (!(checker.getTypeFromTypeNode(parameter.constraint).flags & Index)) return false;
  const values = membersOf(checker.getTypeFromTypeNode(mapped.type));
  return !values.some((part) => part.flags & Instantiable & ~Conditional);
}

function typeText(checker, node) {
  if (!isNamed(node)) return null;
  const flags = ts.TypeFormatFlags;
  return checker.typeToString(
    checker.getTypeAtLocation(node),
    node,
    flags.NoTruncation | flags.UseAliasDefinedOutsideCurrentScope | flags.AllowUniqueESSymbolType,
  );
}

/** What `call` calls, constructs or renders. */
function calleeOf(call) {
  if (ts.isCallExpression(call) || ts.isNewExpression(call)) return call.expression;
  if (ts.isTaggedTemplateExpression(call)) return call.tag;
  return ts.isJsxOpeningLikeElement(call) ? call.tagName : undefined;
}

/**
 * The innermost call whose callee is or ends in `node`. A component's tag stands
 * deeper, inside the callee of the `new` that checks its props.
 */
function callOf(node, component) {
  for (; node.parent; node = node.parent) {
    const call = node.parent;
    const callee = calleeOf(call);
    if (component) {
      if (callee === node && ts.isNewExpression(call)) return call;
    } else if (callee) {
      return callee === node ? call : undefined;
    }
    if (ts.isFunctionLike(call) || ts.isStatement(call)) return undefined;
  }
}

/**
 * The signature the component itself has for the use `used` stands for: the only
 * one it has, or the one that takes the same props.
 */
function ownSignature(checker, tag, used, call) {
  const type = checker.getTypeAtLocation(tag);
  const { Construct, Call } = ts.SignatureKind;
  const constructs = checker.getSignaturesOfType(type, Construct);
  const own = constructs.length ? constructs : checker.getSignaturesOfType(type, Call);
  if (own.length < 2) return own[0];
  const props = ({ parameters: [first] }) =>
    first && checker.getTypeOfSymbolAtLocation(first, call);
  return own.find((signature) => props(signature) === props(used));
}

function selected(checker, node, component) {
  const call = callOf(node, component);
  let signature = call && checker.getResolvedSignature(call);
  if (component && signature) signature = ownSignature(checker, node, signature, call);
  if (!signature) return null;
  const flags = ts.TypeFormatFlags;
  const text = checker.signatureToString(
    signature,
    call,
    flags.NoTruncation | flags.UseAliasDefinedOutsideCurrentScope,
  );
  const { declaration } = signature;
  return {
    text,
    declaration:
      declaration && !ts.isJSDocSignature(declaration) ? describe(checker, declaration) : null,
    named: definitions(checker, node),
  };
}

const projects = new Map();

function answer({ config, holds, extra, queries }) {
  const project = once(projects, config, () => new Project(config));
  if (holds) return project.holds(holds);
  const program = project.program(extra);
  const checker = program.getTypeChecker();
  return queries.map(({ file, kind, component, at }) => {
    const source = program.getSourceFile(file);
    if (!source) return null;
    return at.map((position) => {
      const node = nodeAt(source, position);
      if (kind === "definition") return definitions(checker, node);
      if (kind === "type") return typeText(checker, node);
      return selected(checker, node, component);
    });
  });
}

send({ done: ts.version });
for (;;) {
  const request = receive();
  try {
    send({ done: answer(request) });
  } catch (error) {
    send({ failed: String(error?.message ?? error) });
  }
}
