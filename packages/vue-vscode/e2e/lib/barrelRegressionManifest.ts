/**
 * Focused barrel-export regression contract.
 *
 * The broader legacy barrel fixture also exercises unfinished IDE features.
 * These nine rows are the typed public-surface checks that must stay green on
 * every required provider route.
 */
export const BARREL_REGRESSION_SUITE_GLOB = "barrel-type-integrity.test";

export const BARREL_EXPORTS_SUITE_GLOB = "barrel-exports.test";

const BARREL_REGRESSION_TEST_IDS = [
  "hover on <Button> tag shows label, disabled, size props",
  "hover on <Overlay> tag shows zIndex, duration, show, lockScroll props",
  "completions inside <Button > include label, disabled, size, @click",
  "completions inside <Overlay > include zIndex, duration, show, lockScroll",
  "hover on Button import binding shows component type, not any",
  "hover on Overlay import binding shows component type, not any",
  "hover on :show value shows boolean type",
  "hover on :zIndex prop name shows number type",
  "hover on label= string value shows string type",
] as const;

const BARREL_EXPORTS_TEST_IDS = [
  "barrel imports resolve and only the unlabeled Button reports a prop error",
  "hover on the barrel export exposes the component props",
  "the barrel module specifier opens the authored component definition",
  "the barrel export name resolves to the authored component",
  "the imported component binding resolves to the authored component",
  "revealing the barrel export opens the authored component",
] as const;

/** CI requires the typed surface. An explicit suite selection also verifies its complete inventory. */
export function selectBarrelSuite(only?: string, { mixedFixtures = false } = {}) {
  const suites = [
    { glob: BARREL_REGRESSION_SUITE_GLOB, testIds: BARREL_REGRESSION_TEST_IDS },
    { glob: BARREL_EXPORTS_SUITE_GLOB, testIds: BARREL_EXPORTS_TEST_IDS },
  ];
  if (!only) return suites[0];
  const matches = suites.filter(({ glob }) => (glob + ".js").includes(only));
  // A matrix-wide filter only overrides the default when it selects a specific barrel suite.
  if (mixedFixtures && matches.length !== 1) return suites[0];
  if (matches.length !== 1) throw new Error("Select one barrel fixture suite: " + only);
  return matches[0];
}
