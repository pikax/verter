import type { VerterHost } from "@verter/native";
import type { BuildProblem } from "../diagnostics";
import type { AuthoredStyleBlock } from "../host-session/catalog";

interface HostStructureRange {
  start: number;
  end: number;
  /** Versioned encoding tag of `start`/`end`. */
  encoding: string;
}

interface HostStructureAttribute {
  name?: { normalized: string };
  value?: string | null;
  fullRange: HostStructureRange;
}

/** One top-level block of a carrier, as the host's parser registered it. */
export interface CarrierSection {
  blockToken: string;
  role: { kind: string; scoped?: boolean };
  authoredName: { spelling: string };
  openingRange: HostStructureRange;
  contentRange: HostStructureRange;
  attributes: HostStructureAttribute[];
}

interface HostDocumentStructure {
  blocks: Array<{ kind: string; section?: CarrierSection }>;
}

/** The host answers every range in the unit the request asked for; anything else is refused. */
function expectUtf16(range: HostStructureRange): void {
  if (range.encoding !== "utf16.v1") {
    throw new Error(
      `document structure range declares encoding '${String(range.encoding)}'; expected 'utf16.v1'`,
    );
  }
}

/** The carrier's blocks in source order; empty when the host does not hold it. */
export function carrierSections(host: VerterHost, filename: string): CarrierSection[] {
  const encoded = host.getDocumentStructure(filename, "utf16.v1");
  if (encoded === null) return [];
  const structure = JSON.parse(encoded) as HostDocumentStructure;
  const sections: CarrierSection[] = [];
  for (const block of structure.blocks) {
    if (block.kind === "section" && block.section) sections.push(block.section);
  }
  return sections;
}

function attributeOf(section: CarrierSection, name: string): HostStructureAttribute | undefined {
  return section.attributes.find((entry) => entry.name?.normalized === name);
}

/**
 * A problem with one attribute of a block. The message starts with the block's
 * tag and the attribute, and the place is the attribute.
 */
export function attributeProblem(
  section: CarrierSection,
  name: "lang" | "src",
  message: string,
): BuildProblem {
  const attribute = attributeOf(section, name);
  const range = attribute?.fullRange ?? section.openingRange;
  expectUtf16(range);
  const tag = section.authoredName.spelling;
  const written = attribute ? ` ${name}="${attribute.value ?? ""}"` : "";
  return { message: `<${tag}${written}> ${message}`, offset: range.start };
}

/** The style languages Vite's CSS pipeline takes. */
const VITE_STYLE_LANGUAGES = new Set([
  "css",
  "less",
  "sass",
  "scss",
  "styl",
  "stylus",
  "pcss",
  "postcss",
  "sss",
]);

/** The `<style>` blocks in a language Vite's CSS pipeline does not take. */
export function unsupportedStyles(sections: readonly CarrierSection[]): BuildProblem[] {
  return sections
    .filter((section) => {
      const lang = attributeOf(section, "lang")?.value;
      return section.role.kind === "style" && !!lang && !VITE_STYLE_LANGUAGES.has(lang);
    })
    .map((section) =>
      attributeProblem(
        section,
        "lang",
        "cannot be compiled: Vite compiles CSS, Sass, SCSS, Less, Stylus and PostCSS only",
      ),
    );
}

/** The first block of `kind` whose content comes from a file named by `src`. */
export function externalSection(
  sections: readonly CarrierSection[],
  kind: string,
): CarrierSection | undefined {
  return sections.find(
    (section) => section.role.kind === kind && attributeOf(section, "src") !== undefined,
  );
}

/**
 * The authored `<style>` blocks. `external` gives, under a block's token, the
 * file a block with `src` takes its content from.
 */
export function styleEntries(
  sections: readonly CarrierSection[],
  source: string,
  external: ReadonlyMap<string, string>,
): AuthoredStyleBlock[] {
  const entries: AuthoredStyleBlock[] = [];
  for (const section of sections) {
    if (section.role.kind !== "style") continue;
    const { start, end } = section.contentRange;
    if (start > end) {
      throw new Error(`document structure content range ${start}..${end} is inverted`);
    }
    expectUtf16(section.contentRange);
    const module = attributeOf(section, "module");
    const file = external.get(section.blockToken);
    entries.push({
      blockToken: section.blockToken,
      content: source.slice(start, end),
      ...(file === undefined ? {} : { file }),
      lang: attributeOf(section, "lang")?.value ?? "css",
      scoped: section.role.scoped ?? false,
      module: module === undefined ? false : (module.value ?? true),
    });
  }
  return entries;
}
