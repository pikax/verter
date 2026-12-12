/**
 * @ai-generated - Verifies that the canonical local and CI VS Code E2E routes
 * are derived from one inventory and remain complete across all provider rails.
 */
import { describe, expect, it } from "vitest";

import { FIXTURE_SUITE_GLOBS, suiteAllowedForFixture } from "./fixtureSuiteMap";
import { selectBarrelSuite } from "./barrelRegressionManifest";
import {
  PROJECTLESS_CONTRACT_LOADED_FILES,
  PROJECTLESS_CONTRACT_TEST_IDS,
} from "./projectlessContractManifest";

import {
  E2E_CI_SHARD_COUNT,
  E2E_CI_SHARD_COUNTS,
  E2E_CI_TIERS,
  E2E_FIXTURE_WEIGHTS,
  EDITOR_ACCEPTANCE_ROUTES,
  EXTENSION_ACCEPTANCE_ROUTES,
  NON_REQUIRED_E2E_ROUTES,
  STANDARD_E2E_FIXTURES,
  TYPE_PROVIDER_ROUTES,
  buildE2eCiRouteInventory,
  buildE2eCiShards,
  buildE2eRouteInventory,
  buildGitHubActionsMatrix,
  buildRequiredE2eRouteInventory,
  e2eRouteLabel,
  e2eRouteWeight,
  parseE2eRouteLabel,
  resolveE2eFixtureSelection,
  selectE2eRoutes,
  selectE2eRoutesByLabels,
  selectE2eRunRoutes,
} from "./routeInventory";

describe("VS Code E2E route inventory", () => {
  it("derives the local runner and CI matrix from the same unique route inventory", () => {
    const routes = buildE2eRouteInventory();
    const labels = routes.map(({ fixture, typeProvider }) => `${fixture}@${typeProvider}`);
    const matrix = buildGitHubActionsMatrix();

    expect(routes).toHaveLength(47);
    expect(routes.filter((route) => route.typeProvider === "tsserver")).toHaveLength(14);
    expect(routes.filter((route) => route.typeProvider === "tsgo")).toHaveLength(14);
    expect(routes.filter((route) => route.typeProvider === "shared-tsgo")).toHaveLength(15);
    // The editor-owned tier is never selected automatically, so it appears
    // exactly once — on the fixture that exists to exercise it.
    expect(routes.filter((route) => route.typeProvider === "editor-tsserver")).toHaveLength(1);
    // Same for the extension-hosted tier: one acceptance route, on the
    // out-of-tree workspace that is the only layout able to discriminate its
    // project-bound TypeScript resolution.
    expect(routes.filter((route) => route.typeProvider === "extension")).toHaveLength(1);
    expect(routes.filter((route) => route.typeProvider === "off")).toHaveLength(2);
    expect(new Set(labels).size).toBe(labels.length);

    // The CI matrices are the required inventory, split into the pull request
    // tier and the tsserver tier (the scheduled `tsserver nightly` workflow)
    // and grouped into runner shards: every required route lands in exactly
    // one shard of exactly one tier, and nothing outside it does.
    expect(matrix).toEqual(buildGitHubActionsMatrix("pr"));
    const scheduled: string[] = [];
    for (const tier of E2E_CI_TIERS) {
      const tierMatrix = buildGitHubActionsMatrix(tier);
      const count = E2E_CI_SHARD_COUNTS[tier];
      expect(tierMatrix.include).toHaveLength(count);
      expect(tierMatrix.include.map((entry) => entry.shard)).toEqual(
        Array.from({ length: count }, (_, index) => String(index + 1)),
      );
      for (const entry of tierMatrix.include) {
        expect(entry.shard_count).toBe(String(count));
        for (const route of selectE2eRoutesByLabels(entry.routes)) {
          const engine = route.typeProvider;
          expect(engine === "tsserver" || engine === "editor-tsserver", e2eRouteLabel(route)).toBe(
            tier === "tsserver",
          );
          scheduled.push(e2eRouteLabel(route));
        }
      }
    }
    const required = buildRequiredE2eRouteInventory();
    expect(scheduled.sort()).toEqual(required.map(e2eRouteLabel).sort());
    expect(E2E_CI_SHARD_COUNT).toBe(E2E_CI_SHARD_COUNTS.pr);
  });

  describe("CI shards", () => {
    it("weights every fixture the inventory declares, so a new fixture cannot be silently unbalanced", () => {
      for (const { fixture } of buildE2eRouteInventory()) {
        expect(E2E_FIXTURE_WEIGHTS[fixture], fixture).toBeGreaterThan(0);
      }
      expect(() => e2eRouteWeight({ fixture: "not-a-fixture", typeProvider: "tsgo" })).toThrow(
        /no E2E duration weight/,
      );
    });

    it.each(E2E_CI_TIERS)(
      "bin-packs the %s tier by duration weight into balanced, deterministic shards",
      (tier) => {
        const count = E2E_CI_SHARD_COUNTS[tier];
        const shards = buildE2eCiShards(count, tier);
        const required = buildE2eCiRouteInventory(tier);

        expect(shards).toHaveLength(count);
        expect(shards.every((shard) => shard.routes.length > 0)).toBe(true);
        expect(shards.flatMap((shard) => shard.routes.map(e2eRouteLabel)).sort()).toEqual(
          required.map(e2eRouteLabel).sort(),
        );
        for (const { route } of NON_REQUIRED_E2E_ROUTES) {
          expect(shards.flatMap((shard) => shard.routes)).not.toContainEqual(route);
        }

        // Balanced: the heaviest shard is within two weight units of the lightest.
        // A naive `index % shardCount` assignment leaves the four parity routes
        // (the heaviest by far) stacked on the same shards and fails this bound.
        const loads = shards.map((shard) =>
          shard.routes.reduce((sum, r) => sum + e2eRouteWeight(r), 0),
        );
        expect(Math.max(...loads) - Math.min(...loads)).toBeLessThanOrEqual(2);
        // The pull request tier's inventory order stacks the parity routes so a
        // naive split cannot balance it (the tsserver tier's order happens to
        // spread them, so the contrast is shown on the pr tier only).
        if (tier === "pr") {
          // Each full parity fixture costs about as much as a complete shard.
          for (const { routes } of shards) {
            if (routes.some(({ fixture }) => ["vue-parity", "svelte-parity"].includes(fixture))) {
              expect(routes).toHaveLength(1);
            }
          }
          const heaviest = Math.max(...required.map(e2eRouteWeight));
          const naive = Array.from({ length: count }, (_, shard) =>
            required
              .filter((_, index) => index % count === shard)
              .reduce((sum, r) => sum + e2eRouteWeight(r), 0),
          );
          expect(Math.max(...naive) - Math.min(...naive)).toBeGreaterThanOrEqual(heaviest);
        }

        // Deterministic: the same inventory always yields the same partition.
        expect(buildE2eCiShards(count, tier)).toEqual(shards);
      },
    );

    it("refuses a shard count that cannot hold the inventory", () => {
      expect(() => buildE2eCiShards(0)).toThrow(/shard count/);
      expect(() => buildE2eCiShards(buildE2eCiRouteInventory("pr").length + 1)).toThrow(
        /shard count/,
      );
    });
  });

  describe("selectE2eRunRoutes", () => {
    it("runs the required matrix when nothing selects, and one route for a labelled --fixture", () => {
      expect(selectE2eRunRoutes({})).toEqual(buildRequiredE2eRouteInventory());
      expect(selectE2eRunRoutes({ fixtureArg: "monorepo@tsgo" }).map(e2eRouteLabel)).toEqual([
        "monorepo@tsgo",
      ]);
      expect(
        selectE2eRunRoutes({ envRoutes: "monorepo@tsgo,no-config@off" }).map(e2eRouteLabel),
      ).toEqual(["monorepo@tsgo", "no-config@off"]);
    });

    it("treats an explicitly empty E2E_ROUTES as an error, never as the default matrix", () => {
      // A shard whose matrix entry lost its routes must fail, not run every route.
      expect(() => selectE2eRunRoutes({ envRoutes: "" })).toThrow(/at least one/);
    });

    it("refuses E2E_ROUTES combined with any other selector, including a labelled --fixture", () => {
      // The labelled `--fixture` used to win silently over E2E_ROUTES.
      for (const conflict of [
        { fixtureArg: "monorepo@tsserver" },
        { fixtureArg: "monorepo" },
        { envFixture: "monorepo" },
        { envTypeProvider: "tsgo" },
      ]) {
        expect(() => selectE2eRunRoutes({ envRoutes: "monorepo@tsgo", ...conflict })).toThrow(
          /E2E_ROUTES cannot be combined/,
        );
      }
    });
  });

  describe("selectE2eRoutesByLabels", () => {
    it("selects exactly the listed routes in order, reaching deselected routes on demand", () => {
      const routes = selectE2eRoutesByLabels(
        "svelte-parity@tsgo, monorepo@tsserver,out-of-tree-monorepo@extension",
      );
      expect(routes.map(e2eRouteLabel)).toEqual([
        "svelte-parity@tsgo",
        "monorepo@tsserver",
        "out-of-tree-monorepo@extension",
      ]);
    });

    it("refuses an empty, duplicated, or unknown selection", () => {
      expect(() => selectE2eRoutesByLabels("")).toThrow(/at least one/);
      expect(() => selectE2eRoutesByLabels(" , ")).toThrow(/empty field/);
      // An empty field is a malformed list, never silently dropped.
      expect(() => selectE2eRoutesByLabels("monorepo@tsgo,,no-config@off")).toThrow(/empty/);
      expect(() => selectE2eRoutesByLabels("monorepo@tsgo,")).toThrow(/empty/);
      expect(() => selectE2eRoutesByLabels("monorepo@tsgo,monorepo@tsgo")).toThrow(/twice/);
      expect(() => selectE2eRoutesByLabels("monorepo@nope")).toThrow(/Unsupported/);
      expect(() => selectE2eRoutesByLabels("nope@tsgo")).toThrow(/matched nothing/);
    });
  });

  it("keeps a deselected route selectable while excluding it from the required matrix", () => {
    const required = buildRequiredE2eRouteInventory();
    const inventory = buildE2eRouteInventory();

    expect(NON_REQUIRED_E2E_ROUTES).toHaveLength(15);
    expect(NON_REQUIRED_E2E_ROUTES.map(({ route }) => e2eRouteLabel(route)).sort()).toEqual(
      [
        "barrel-exports@shared-tsgo",
        "composite-paths@shared-tsgo",
        "editor-owned-project@shared-tsgo",
        "monorepo@shared-tsgo",
        "out-of-tree-monorepo@extension",
        "path-aliases@shared-tsgo",
        "single-project@shared-tsgo",
        "single-project@tsgo",
        "single-project@tsserver",
        "svelte-contract@shared-tsgo",
        "svelte-parity@shared-tsgo",
        "tsconfig-extends@shared-tsgo",
        "tsconfig-references@shared-tsgo",
        "vue-contract@shared-tsgo",
        "vue-parity@shared-tsgo",
      ].sort(),
    );
    const extensionRoute = NON_REQUIRED_E2E_ROUTES.find(
      ({ route }) => route.typeProvider === "extension",
    );
    expect(extensionRoute?.route).toEqual({
      fixture: "out-of-tree-monorepo",
      typeProvider: "extension",
    });
    expect(extensionRoute?.reason).toMatch(/TypeProviderKind::Tsserver/);
    // A deselected route must not read as merely broken: the reason states the
    // interim containment the product ships, so the next reader knows the
    // setting warns instead of silently answering nothing.
    expect(extensionRoute?.reason).toMatch(/contained/i);
    expect(extensionRoute?.reason).toMatch(/warn/i);

    // Every deselected route is a declared route: the required set is the
    // inventory minus exactly those, never a set that drops a route silently.
    for (const { route } of NON_REQUIRED_E2E_ROUTES) {
      expect(inventory).toContainEqual(route);
      expect(required).not.toContainEqual(route);
    }
    expect(required).toHaveLength(inventory.length - NON_REQUIRED_E2E_ROUTES.length);

    // The default (unselected) run is the required matrix.
    expect(selectE2eRoutes({})).toEqual(required);
    // An explicit selector still reaches it, by label and by fixture.
    expect(parseE2eRouteLabel("out-of-tree-monorepo@extension")).toEqual(extensionRoute?.route);
    expect(selectE2eRoutes({ fixture: "out-of-tree-monorepo" })).toEqual([extensionRoute?.route]);
    expect(selectE2eRoutes({ typeProvider: "extension" })).toEqual([extensionRoute?.route]);

    for (const fixture of ["vue-parity", "svelte-parity"] as const) {
      for (const typeProvider of ["tsserver", "tsgo"] as const) {
        expect(required).toContainEqual({ fixture, typeProvider });
      }
      expect(required).not.toContainEqual({ fixture, typeProvider: "shared-tsgo" });
    }
    for (const fixture of ["mixed-parity", "multi-root-parity", "ecosystem-parity"] as const) {
      for (const typeProvider of TYPE_PROVIDER_ROUTES) {
        expect(required).toContainEqual({ fixture, typeProvider });
      }
    }
  });

  it("runs every configured standard fixture on all three provider routes", () => {
    const routes = buildE2eRouteInventory();

    for (const fixture of STANDARD_E2E_FIXTURES) {
      const providers = routes
        .filter((route) => route.fixture === fixture)
        .map((route) => route.typeProvider)
        .sort();
      expect(providers).toEqual([...TYPE_PROVIDER_ROUTES].sort());
    }
  });

  it("runs projectless fixtures only on the explicit provider-off route", () => {
    const routes = buildE2eRouteInventory();
    for (const fixture of ["no-config", "single-file"] as const) {
      expect(routes.filter((route) => route.fixture === fixture)).toEqual([
        { fixture, typeProvider: "off" },
      ]);
      expect(FIXTURE_SUITE_GLOBS[fixture]).toEqual(["projectless-contract.test"]);
    }
    expect(PROJECTLESS_CONTRACT_LOADED_FILES).toEqual(["projectless-contract.test.js"]);
    expect(PROJECTLESS_CONTRACT_TEST_IDS).toHaveLength(4);
    expect(new Set(PROJECTLESS_CONTRACT_TEST_IDS).size).toBe(PROJECTLESS_CONTRACT_TEST_IDS.length);
  });

  it("keeps barrel CI focused on the exact typed public-surface regression contract", () => {
    const required = selectBarrelSuite();
    const exports = selectBarrelSuite("barrel-exports.test");
    for (const fixture of Object.keys(FIXTURE_SUITE_GLOBS)) {
      for (const file of [required.glob + ".js", exports.glob + ".js"]) {
        expect(suiteAllowedForFixture(fixture, file), `${fixture}: ${file}`).toBe(
          fixture === "barrel-exports",
        );
      }
    }
    expect(required.glob).toBe("barrel-type-integrity.test");
    expect(new Set(required.testIds).size).toBe(9);
    expect(exports.glob).toBe("barrel-exports.test");
    expect(exports.testIds).toContain("revealing the barrel export opens the authored component");
    expect(() => selectBarrelSuite("unrelated")).toThrow();
    expect(selectBarrelSuite("completion.test", { mixedFixtures: true })).toEqual(required);
    expect(selectBarrelSuite(".test", { mixedFixtures: true })).toEqual(required);
  });

  it("retains the explicit editor-owned acceptance routes without inventing managed coverage", () => {
    const routes = buildE2eRouteInventory();
    for (const required of EDITOR_ACCEPTANCE_ROUTES) {
      expect(routes).toContainEqual(required);
    }
    expect(routes).not.toContainEqual({ fixture: "editor-owned-project", typeProvider: "tsgo" });
  });

  it("retains the extension-hosted acceptance route on its out-of-tree workspace", () => {
    const routes = buildE2eRouteInventory();
    for (const required of EXTENSION_ACCEPTANCE_ROUTES) {
      expect(routes).toContainEqual(required);
    }
    // The extension provider is never selected by the standard matrix: its
    // resolution model needs a workspace outside this repository, and an in-repo
    // fixture would pass against the very defect the route exists to catch.
    expect(routes).not.toContainEqual({ fixture: "monorepo", typeProvider: "extension" });
    expect(routes).not.toContainEqual({
      fixture: "out-of-tree-monorepo",
      typeProvider: "tsserver",
    });
  });

  it("expands fixture-only selectors and fails closed when a selector matches no route", () => {
    expect(selectE2eRoutes({ fixture: "svelte-contract" })).toEqual(
      TYPE_PROVIDER_ROUTES.map((typeProvider) => ({
        fixture: "svelte-contract",
        typeProvider,
      })),
    );
    expect(() => selectE2eRoutes({ fixture: "sveltte-contract" })).toThrow(/matched nothing/i);
    expect(() => selectE2eRoutes({ typeProvider: "unsupported" })).toThrow(
      /unsupported.*provider/i,
    );
    expect(() => parseE2eRouteLabel("sveltte-contract@tsgo")).toThrow(/matched nothing/i);
    expect(() => parseE2eRouteLabel("no-config@shared-tsgo")).toThrow(/matched nothing/i);
    expect(() => parseE2eRouteLabel("no-config@tsgo")).toThrow(/matched nothing/i);
    expect(parseE2eRouteLabel("no-config@off")).toEqual({
      fixture: "no-config",
      typeProvider: "off",
    });
  });
});

describe("resolveE2eFixtureSelection", () => {
  it("resolves the ordinary selections a launcher is given", () => {
    expect(resolveE2eFixtureSelection({})).toEqual({
      fixture: "single-project",
      typeProvider: "",
    });
    expect(resolveE2eFixtureSelection({ rawFixture: "barrel-exports" })).toEqual({
      fixture: "barrel-exports",
      typeProvider: "",
    });
    expect(resolveE2eFixtureSelection({ rawFixture: "no-config", typeProvider: "off" })).toEqual({
      fixture: "no-config",
      typeProvider: "off",
    });
    // The `<fixture>@<provider>` spelling, and it beats the separate variable.
    expect(
      resolveE2eFixtureSelection({ rawFixture: "monorepo@tsgo", typeProvider: "tsserver" }),
    ).toEqual({ fixture: "monorepo", typeProvider: "tsgo" });
  });

  it("refuses a selection that names no route, before anyone builds a path from it", () => {
    // A launcher joins this onto `e2e/fixtures/`, so an unchecked value escapes
    // the fixture directory: `../..` is `packages/vue-vscode`, which has a
    // `package.json` and a pnpm-managed `node_modules`. Deciding to replace a
    // dependency tree is now a real action, so the value that selects the tree
    // has to name a route that exists.
    expect(() => resolveE2eFixtureSelection({ rawFixture: "../.." })).toThrow(/matched nothing/i);
    expect(() => resolveE2eFixtureSelection({ rawFixture: ".." })).toThrow(/matched nothing/i);
    expect(() => resolveE2eFixtureSelection({ rawFixture: "/etc" })).toThrow(/matched nothing/i);
    expect(() =>
      resolveE2eFixtureSelection({ rawFixture: "../../../e2e/fixtures/single-project" }),
    ).toThrow(/matched nothing/i);
    // A real fixture directory that is not a route is still not selectable here.
    expect(() => resolveE2eFixtureSelection({ rawFixture: "external-ts-dx" })).toThrow(
      /matched nothing/i,
    );
    expect(() => resolveE2eFixtureSelection({ rawFixture: "single-project@nope" })).toThrow(
      /unsupported.*provider/i,
    );
  });
});
