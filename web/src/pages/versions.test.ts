import { describe, expect, it } from "vitest";
import { entryToInput } from "../components/EntryForm";
import type { Entry, Me, ProjectSettings } from "../types";
import { detailsVersion } from "./ProjectSettings";
import { profileVersion } from "./Settings";

const project = (version: number, name = "Engine", policy = {}) =>
  ({ project: { name, repo: "", default_branch: "main", visibility: "studio", team_id: null }, description: "", policy, version }) as unknown as ProjectSettings;

describe("the version a save goes over", () => {
  it("is the entry's own", () => {
    expect(entryToInput({ version: 7 } as Entry).expected_version).toBe(7);
  });
  it("moves on past a new policy, which the project's details form doesn't touch", () => {
    expect(detailsVersion(project(3), project(4, "Engine", { tests: {} }))).toBe(4);
  });
  it("stays where the form was opened when someone changed the details", () => {
    expect(detailsVersion(project(3), project(4, "Renamed"))).toBe(3);
  });
  it("does the same on one's own page: a new role is no clash, a new name is", () => {
    const me = (version: number, name = "Jun", role = "member") => ({ version, name, title: "", role }) as Me;
    expect(profileVersion(me(3), me(4, "Jun", "admin"))).toBe(4);
    expect(profileVersion(me(3), me(4, "Jun Park"))).toBe(3);
  });
});
