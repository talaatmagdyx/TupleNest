import { beforeEach, describe, expect, it } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import App from "./App";
import { CONNECTION, backend, type Backend } from "./test/backend";
import type { ConnectionRecord } from "./ipc/types";

/** Sharing a workspace, as the app wires it: Settings › Sharing, and the
 *  password an imported profile asks for on its first connect. */

/** A profile as `profiles_import_apply` stores it: no password, and the mark. */
const IMPORTED: ConnectionRecord = {
  ...CONNECTION,
  id: "imp1",
  name: "team analytics",
  environment: "staging",
  secretRef: null,
  optionsJson: '{"askPassword":true}',
};

let be: Backend;
beforeEach(() => {
  be = backend();
  be.on("connection_list", () => [CONNECTION, IMPORTED]);
  be.on("workspace_folder_get", () => ({ enabled: false, path: null }));
});

const mount = async () => {
  const user = userEvent.setup();
  render(<App />);
  await screen.findAllByText(CONNECTION.name);
  return user;
};

const palette = async (user: ReturnType<typeof userEvent.setup>, term: string) => {
  await user.keyboard("{Meta>}k{/Meta}");
  await user.type(await screen.findByPlaceholderText(/type a command/i), term);
  await user.keyboard("{Enter}");
};

describe("App — an imported profile's first connect", () => {
  it("asks for the password in the editor instead of connecting without one", async () => {
    const user = await mount();
    await palette(user, "Connect to team analytics");
    expect(await screen.findByText(/Imported profile: enter its password/)).toBeInTheDocument();
    expect(screen.getByDisplayValue("team analytics")).toBeInTheDocument();
    expect(be.sent("pg_connect")).toHaveLength(0);
  });

  it("saves the typed password and connects", async () => {
    be.on("connection_save", (a) => ({ ...IMPORTED, secretRef: "ref-9", optionsJson: null, ...(a.input as object), id: "imp1" }));
    const user = await mount();
    await palette(user, "Connect to team analytics");
    await user.type(await screen.findByPlaceholderText(/password/i), "s3cret");
    await user.click(screen.getByRole("button", { name: /^Save & Connect$/ }));
    await waitFor(() => expect(be.sent("connection_save")).toHaveLength(1));
    const input = be.sent("connection_save")[0].input as Record<string, unknown>;
    expect(input).toMatchObject({ id: "imp1", password: "s3cret", environment: "staging" });
    await waitFor(() => expect(be.sent("pg_connect")).toHaveLength(1));
  });

  it("connects an ordinary profile straight away", async () => {
    const user = await mount();
    await palette(user, "Connect to local dev");
    await waitFor(() => expect(be.sent("pg_connect")).toHaveLength(1));
    expect(screen.queryByText(/Imported profile: enter its password/)).not.toBeInTheDocument();
  });
});

describe("App — Settings › Sharing", () => {
  it("lists the saved profiles to export", async () => {
    const user = await mount();
    await palette(user, "Open settings");
    await user.click(await screen.findByRole("button", { name: "Sharing" }));
    expect(await screen.findByLabelText(`Export ${IMPORTED.name}`)).toBeChecked();
    expect(screen.getByRole("checkbox", { name: /Keep saved queries and notebooks in a folder/ })).not.toBeChecked();
  });
});
