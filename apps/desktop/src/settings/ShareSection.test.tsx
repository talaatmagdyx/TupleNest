import { beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { invoke } from "@tauri-apps/api/core";
import { ShareSection } from "./ShareSection";
import { CONNECTION, PROD } from "../test/backend";
import type { FolderPreview, FolderSetting, ProfilesPreview } from "../lib/share";

const invokeMock = vi.mocked(invoke);

const PREVIEW: ProfilesPreview = {
  token: "t1",
  file: "team.json",
  rows: [
    { index: 0, name: "Analytics", engine: "postgres", environment: "staging", target: "u@db:5432/a", ssh: false, status: "new", error: null },
    { index: 1, name: "prod db", engine: "postgres", environment: "prod", target: "u@prod:5432/p", ssh: true, status: "exists", error: null },
    { index: 2, name: "Broken", engine: "postgres", environment: null, target: "u@:0/x", ssh: false, status: "invalid", error: "The port is 0." },
  ],
};

const FOLDER: FolderPreview = {
  token: "f1",
  folder: "team-sql",
  rows: [
    { index: 0, kind: "query", file: "queries/weekly.sql", name: "Weekly", detail: "select 1", status: "new", error: null },
    { index: 1, kind: "notebook", file: "notebooks/refunds.md", name: "Refunds", detail: "3 cells", status: "exists", error: null },
  ],
};

type Calls = Record<string, (a: Record<string, unknown>) => unknown>;

function backend(over: Calls = {}, folder: FolderSetting = { enabled: false, path: null }) {
  const handlers: Calls = {
    workspace_folder_get: () => folder,
    profiles_export: () => ({ path: "/Users/me/team.json", count: 2 }),
    profiles_import_preview: () => PREVIEW,
    profiles_import_apply: (a) => (a.chosen as number[]).map((i) => ({ id: `new-${i}` })),
    workspace_folder_choose: () => ({ setting: { enabled: true, path: "/Users/me/team-sql" }, written: 4, errors: [] }),
    workspace_folder_set_enabled: (a) => ({
      setting: { enabled: a.enabled as boolean, path: folder.path },
      written: a.enabled ? 4 : 0,
      errors: [],
    }),
    workspace_folder_import_preview: () => FOLDER,
    workspace_folder_import_apply: () => ({ queries: 1, notebooks: 1, errors: [] }),
    ...over,
  };
  invokeMock.mockImplementation((async (cmd: string, args?: Record<string, unknown>) => {
    const h = handlers[cmd];
    if (!h) throw new Error(`no handler for ${cmd}`);
    return h(args ?? {});
  }) as never);
}

const sent = (cmd: string) => invokeMock.mock.calls.filter((c) => c[0] === cmd).map((c) => c[1]);

beforeEach(() => {
  invokeMock.mockReset();
});

describe("ShareSection — exporting profiles", () => {
  it("exports the ticked profiles by id, never a path, and says no password went with them", async () => {
    backend();
    const user = userEvent.setup();
    render(<ShareSection connections={[CONNECTION, PROD]} onImported={vi.fn()} />);
    await user.click(screen.getByLabelText(`Export ${PROD.name}`));
    await user.click(screen.getByRole("button", { name: "Export profiles…" }));
    await waitFor(() => expect(sent("profiles_export")).toHaveLength(1));
    expect(sent("profiles_export")[0]).toEqual({ ids: [CONNECTION.id] });
    expect(await screen.findByRole("status")).toHaveTextContent(/with no passwords/);
  });

  it("cannot export nothing", async () => {
    backend();
    const user = userEvent.setup();
    render(<ShareSection connections={[CONNECTION]} onImported={vi.fn()} />);
    await user.click(screen.getByLabelText(`Export ${CONNECTION.name}`));
    expect(screen.getByRole("button", { name: "Export profiles…" })).toBeDisabled();
  });

  it("says nothing when the save panel was cancelled", async () => {
    backend({ profiles_export: () => null });
    const user = userEvent.setup();
    render(<ShareSection connections={[CONNECTION]} onImported={vi.fn()} />);
    await user.click(screen.getByRole("button", { name: "Export profiles…" }));
    await waitFor(() => expect(sent("profiles_export")).toHaveLength(1));
    expect(screen.queryByRole("status")).not.toBeInTheDocument();
  });
});

describe("ShareSection — importing profiles", () => {
  it("previews the file: new, same name, and why a row cannot be imported", async () => {
    backend();
    const user = userEvent.setup();
    render(<ShareSection connections={[CONNECTION, PROD]} onImported={vi.fn()} />);
    await user.click(screen.getByRole("button", { name: "Import profiles…" }));
    const region = await screen.findByRole("region", { name: "Profiles to import" });
    expect(region).toHaveTextContent("team.json");
    expect(region).toHaveTextContent("Analytics");
    expect(region).toHaveTextContent("· staging");
    expect(region).toHaveTextContent("The port is 0.");
    expect(screen.getByLabelText("What to do with prod db")).toHaveValue("import");
    expect(screen.getByRole("option", { name: /Keep both/ })).toBeInTheDocument();
    expect(screen.queryByLabelText("What to do with Broken")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Import 2" })).toBeInTheDocument();
  });

  it("imports what was chosen, with the preview's token, and says each asks for its password", async () => {
    backend();
    const onImported = vi.fn();
    const user = userEvent.setup();
    render(<ShareSection connections={[CONNECTION, PROD]} onImported={onImported} />);
    await user.click(screen.getByRole("button", { name: "Import profiles…" }));
    await user.selectOptions(await screen.findByLabelText("What to do with prod db"), "skip");
    await user.click(screen.getByRole("button", { name: "Import 1" }));
    await waitFor(() => expect(sent("profiles_import_apply")).toHaveLength(1));
    expect(sent("profiles_import_apply")[0]).toEqual({ token: "t1", chosen: [0] });
    expect(await screen.findByRole("status")).toHaveTextContent(/asks for its password the first time you connect/);
    expect(onImported).toHaveBeenCalledOnce();
    expect(screen.queryByRole("region", { name: "Profiles to import" })).not.toBeInTheDocument();
  });

  it("shows why a file was refused", async () => {
    backend({
      profiles_import_preview: () => {
        throw new Error("This profiles file is version 2; this TupleNest reads version 1. Update TupleNest to import it.");
      },
    });
    const user = userEvent.setup();
    render(<ShareSection connections={[]} onImported={vi.fn()} />);
    await user.click(screen.getByRole("button", { name: "Import profiles…" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("version 2");
  });
});

describe("ShareSection — the folder", () => {
  it("is off by default; turning it on chooses a folder in the native panel", async () => {
    backend();
    const user = userEvent.setup();
    render(<ShareSection connections={[]} onImported={vi.fn()} />);
    const box = await screen.findByRole("checkbox", { name: /Keep saved queries and notebooks in a folder/ });
    await waitFor(() => expect(box).toBeEnabled());
    expect(box).not.toBeChecked();
    expect(screen.getByText(/result rows never are/)).toBeInTheDocument();
    await user.click(box);
    await waitFor(() => expect(sent("workspace_folder_choose")).toHaveLength(1));
    // No path goes from the page to the backend.
    expect(sent("workspace_folder_choose")[0]).toBeUndefined();
    expect(await screen.findByText("/Users/me/team-sql")).toBeInTheDocument();
    expect(screen.getByRole("status")).toHaveTextContent("Wrote 4 files");
    expect(box).toBeChecked();
  });

  it("turns off and back on for the folder chosen before", async () => {
    backend({}, { enabled: true, path: "/Users/me/team-sql" });
    const user = userEvent.setup();
    render(<ShareSection connections={[]} onImported={vi.fn()} />);
    const box = await screen.findByRole("checkbox", { name: /Keep saved queries/ });
    await waitFor(() => expect(box).toBeChecked());
    await user.click(box);
    await waitFor(() => expect(sent("workspace_folder_set_enabled")).toEqual([{ enabled: false }]));
    expect(box).not.toBeChecked();
    expect(sent("workspace_folder_choose")).toHaveLength(0);
  });

  it("imports from a folder after a preview", async () => {
    backend();
    const onImported = vi.fn();
    const user = userEvent.setup();
    render(<ShareSection connections={[]} onImported={onImported} />);
    await user.click(screen.getByRole("button", { name: "Import from folder…" }));
    const region = await screen.findByRole("region", { name: "Files to import" });
    expect(region).toHaveTextContent("queries/weekly.sql");
    expect(region).toHaveTextContent("Same name as a saved one");
    await user.click(screen.getByRole("button", { name: "Import 2" }));
    await waitFor(() => expect(sent("workspace_folder_import_apply")).toEqual([{ token: "f1", chosen: [0, 1] }]));
    expect(await screen.findByRole("status")).toHaveTextContent("Imported 1 saved query and 1 notebook.");
    expect(onImported).toHaveBeenCalledOnce();
  });
});
