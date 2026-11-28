import { describe, expect, it } from "vitest";
import type { ConnectionRecord } from "../ipc/types";
import { chosenIndexes, defaultChoice, needsPassword } from "./share";

const base = {
  id: "c1",
  name: "Sales prod",
  engine: "postgres",
  environment: "prod",
  color: null,
  readOnly: true,
  host: "db",
  port: 5432,
  database: "sales",
  username: "u",
  secretRef: null,
  tlsMode: "verify-full",
  tlsCaPath: null,
  sshJson: null,
  statementTimeoutMs: 0,
} satisfies ConnectionRecord;

describe("needsPassword", () => {
  it("is true for an imported server profile that has no password yet", () => {
    expect(needsPassword({ ...base, optionsJson: '{"askPassword":true}' })).toBe(true);
  });

  it("is false once a password is saved, for SQLite, and for an ordinary profile", () => {
    expect(needsPassword({ ...base, optionsJson: '{"askPassword":true}', secretRef: "tn-secret-1" })).toBe(false);
    expect(needsPassword({ ...base, engine: "sqlite", optionsJson: '{"askPassword":true}' })).toBe(false);
    expect(needsPassword(base)).toBe(false);
    expect(needsPassword({ ...base, optionsJson: "not json" })).toBe(false);
    expect(needsPassword({ ...base, optionsJson: '{"askPassword":"yes"}' })).toBe(false);
  });
});

describe("import choices", () => {
  const rows = [
    { index: 0, status: "new" as const },
    { index: 1, status: "exists" as const },
    { index: 2, status: "invalid" as const },
  ];

  it("imports new and clashing rows by default, never invalid ones", () => {
    expect(defaultChoice("exists")).toBe("import");
    expect(chosenIndexes(rows, {})).toEqual([0, 1]);
  });

  it("follows what the user picked, and cannot pick an invalid row", () => {
    expect(chosenIndexes(rows, { 1: "skip", 2: "import" })).toEqual([0]);
  });
});
