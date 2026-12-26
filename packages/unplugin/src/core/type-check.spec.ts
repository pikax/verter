import { describe, expect, it } from "vitest";
import { checkerFailure, checkerProblems } from "./type-check";

const TSCONFIG = "/p/tsconfig.json";
const CHECKED = "checking 3 .vue file(s)\n";

describe("the type checker's output", () => {
  it("gives each error its place, with the lines that continue it", () => {
    const stdout = [
      "src/App.vue(15,8): error TS2551: Property 'titel' does not exist.",
      "  Did you mean 'title'?",
      "src/App.vue(3,1): warning VTER1: unused",
      "error TS18003: No inputs were found.",
      "",
    ].join("\r\n");

    expect(checkerProblems(stdout)).toMatchObject([
      {
        file: "src/App.vue",
        loc: { file: "src/App.vue", line: 15, column: 7 },
        code: "TS2551",
        message: "TS2551: Property 'titel' does not exist.\n  Did you mean 'title'?",
      },
      { file: undefined, loc: undefined, code: "TS18003" },
    ]);
  });

  it("passes a finished run that checked components and found no error", () => {
    const stdout = "src/App.vue(3,1): warning VTER1: unused\n";
    expect(checkerFailure(TSCONFIG, { status: 0, stdout, stderr: CHECKED })).toBeNull();
  });

  it.each([
    {
      of: "found an error",
      status: 1,
      stdout: "a.vue(2,3): error TS1: no\n",
      says: "a.vue:2:3: TS1",
    },
    { of: "ended without a report", status: 2, stdout: "", says: "exit code 2" },
    { of: "was stopped", status: null, stdout: "", says: "was stopped" },
  ])("fails a run that $of", ({ status, stdout, says }) => {
    const failure = checkerFailure(TSCONFIG, { status, stdout, stderr: CHECKED });
    expect(failure?.message).toContain(says);
  });

  it.each(["", "checking 0 .vue file(s)\n"])("fails a run that checked no component", (stderr) => {
    const failure = checkerFailure(TSCONFIG, { status: 0, stdout: "", stderr });
    expect(failure?.message).toContain("covered no component");
  });
});
