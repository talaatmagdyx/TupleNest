import { beforeEach, describe, expect, it } from "vitest";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import App from "./App";
import { CONNECTION, RESULT, backend, type Backend } from "./test/backend";

/*
 * Run without timeout: the core lifts the session's statement timeout for
 * one statement (`noTimeout` on pg_query). It is still a Run: the guard asks
 * first, and only what the user confirms goes.
 */

let be: Backend;
beforeEach(() => {
  be = backend();
  be.on("pg_query", () => RESULT);
});

const connectTo = async (name: string) => {
  const user = userEvent.setup();
  render(<App />);
  await screen.findAllByText(CONNECTION.name);
  await user.keyboard("{Meta>}k{/Meta}");
  await user.type(await screen.findByPlaceholderText(/type a command/i), `Connect to ${name}`);
  await user.keyboard("{Enter}");
  await waitFor(() => expect(be.sent("pg_connect")).toHaveLength(1));
  return user;
};

const editor = (sql: string) => {
  const ta = screen.getByRole("textbox", { name: /sql editor/i }) as HTMLTextAreaElement;
  fireEvent.change(ta, { target: { value: sql } });
  ta.focus();
  ta.setSelectionRange(sql.length, sql.length);
};

const runNoTimeout = async (user: ReturnType<typeof userEvent.setup>) => {
  await user.click(screen.getByRole("button", { name: "More ways to run" }));
  await user.click(screen.getByRole("menuitem", { name: "Run without timeout" }));
};

const ran = () => be.sent("pg_query").filter((q) => !q.detached);

describe("Run without timeout", () => {
  it("asks the core to lift the timeout for this statement", async () => {
    const user = await connectTo("local dev");
    editor("select pg_sleep(120)");
    await runNoTimeout(user);
    await waitFor(() => expect(ran()).toHaveLength(1));
    expect(ran()[0]).toMatchObject({ sql: "select pg_sleep(120)", noTimeout: true });
  });

  it("is not asked for by a plain Run", async () => {
    const user = await connectTo("local dev");
    editor("select 1");
    await user.keyboard("{Meta>}{Enter}{/Meta}");
    await waitFor(() => expect(ran()).toHaveLength(1));
    expect(ran()[0]).not.toHaveProperty("noTimeout");
  });

  it("still goes through the guard, and runs what was confirmed without a timeout", async () => {
    const user = await connectTo("prod db");
    editor("delete from users");
    await runNoTimeout(user);
    await user.type(await screen.findByRole("textbox", { name: "Type users to confirm" }), "users");
    await user.click(screen.getByRole("button", { name: /^Run anyway$/ }));
    await waitFor(() => expect(ran()).toHaveLength(1));
    expect(ran()[0]).toMatchObject({ sql: "delete from users", noTimeout: true });
  });

  it("sends nothing when the guard is answered Don't run it", async () => {
    const user = await connectTo("prod db");
    editor("delete from users");
    await runNoTimeout(user);
    await user.click(await screen.findByRole("button", { name: /Don.t run it/ }));
    await new Promise((r) => setTimeout(r, 50));
    expect(ran()).toHaveLength(0);
  });

  it("is in the palette too", async () => {
    const user = await connectTo("local dev");
    editor("select 1");
    await user.keyboard("{Meta>}k{/Meta}");
    await user.type(await screen.findByPlaceholderText(/type a command/i), "Run without timeout");
    await user.keyboard("{Enter}");
    await waitFor(() => expect(ran()[0]).toMatchObject({ noTimeout: true }));
  });

  it("shows the core's timeout error with the way round it", async () => {
    be.on("pg_query", () => {
      throw new Error(
        "Statement timed out [SQLSTATE 57014]\ncanceling statement due to statement timeout\n" +
          "It ran longer than 60 s — the default statement timeout for prod connections (Settings › General). " +
          "To run it with no limit, use Run ▾ › Run without timeout.",
      );
    });
    const user = await connectTo("local dev");
    editor("select pg_sleep(120)");
    await user.keyboard("{Meta>}{Enter}{/Meta}");
    expect(await screen.findByText(/^Statement timed out/, { selector: ".run-status span" })).toBeInTheDocument();
    expect(document.querySelector(".error-box")).toHaveTextContent(/Run ▾ › Run without timeout/);
  });
});
