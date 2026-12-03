import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, render, screen } from "@testing-library/react";
import StatusBar from "./StatusBar";

const base = {
  connected: true,
  isProd: false,
  connName: "customer_analytics",
  tlsMode: "verify-full",
  explorerSource: "live" as const,
  rowsInfo: "200 rows · 12 ms",
  txOpenSince: null,
  // No transaction open in the base case, so the clock is never consulted.
  serverVersion: "18.0",
  osLabel: "macos",
};

describe("StatusBar", () => {
  it("names the connection when connected", () => {
    render(<StatusBar {...base} />);
    expect(screen.getByText("customer_analytics")).toBeInTheDocument();
  });

  it("says disconnected rather than showing a stale name", () => {
    render(<StatusBar {...base} connected={false} />);
    expect(screen.getByText("disconnected")).toBeInTheDocument();
    expect(screen.queryByText("customer_analytics")).not.toBeInTheDocument();
  });

  it("greys the dot when disconnected", () => {
    const { container } = render(<StatusBar {...base} connected={false} />);
    expect((container.querySelector(".dot") as HTMLElement).style.backgroundColor).toBe("var(--tn-tm)");
  });

  it("greens the dot for a non-prod connection", () => {
    const { container } = render(<StatusBar {...base} />);
    expect((container.querySelector(".dot") as HTMLElement).style.backgroundColor).toBe("var(--tn-success)");
  });

  it("reddens the dot on prod — the one place colour carries a warning", () => {
    const { container } = render(<StatusBar {...base} isProd />);
    expect((container.querySelector(".dot") as HTMLElement).style.backgroundColor).toBe("var(--tn-danger)");
  });

  it("shows the TLS mode with a lock", () => {
    render(<StatusBar {...base} />);
    expect(screen.getByText("🔒 verify-full")).toBeInTheDocument();
  });

  it("says plaintext rather than showing a lock for an unencrypted link", () => {
    render(<StatusBar {...base} tlsMode="disabled" />);
    expect(screen.getByText("plaintext")).toBeInTheDocument();
    expect(screen.queryByText(/🔒/)).not.toBeInTheDocument();
  });

  it("reports where the explorer's data came from", () => {
    render(<StatusBar {...base} explorerSource="cached" />);
    expect(screen.getByText("explorer: cached")).toBeInTheDocument();
  });

  it("shows row info when there is any", () => {
    render(<StatusBar {...base} />);
    expect(screen.getByText("200 rows · 12 ms")).toBeInTheDocument();
  });

  it("omits the row segment entirely when empty", () => {
    const { container } = render(<StatusBar {...base} rowsInfo="" />);
    expect(container.querySelectorAll(".bar-sep")).toHaveLength(2);
  });

  it("shows the server version and OS", () => {
    render(<StatusBar {...base} />);
    expect(screen.getByText(/PostgreSQL 18\.0 · macos/)).toBeInTheDocument();
  });

  it("omits the OS suffix when unknown", () => {
    render(<StatusBar {...base} osLabel="" />);
    expect(screen.getByText("PostgreSQL 18.0")).toBeInTheDocument();
  });

  it("identifies the build it is running", () => {
    // Two copies of this app can run at once — an installed release and a
    // local build — and they look identical. Without this, "which build is
    // this?" is only answerable by killing processes and inspecting bundles.
    render(<StatusBar {...base} buildLabel="a1b2c3d+ · 2026-07-20 03:45" />);
    expect(screen.getByText("a1b2c3d+ · 2026-07-20 03:45")).toBeInTheDocument();
  });

  it("shows no build segment when there is nothing to identify", () => {
    const { container } = render(<StatusBar {...base} />);
    expect(container.querySelector(".build")).toBeNull();
  });

  it("omits the version entirely when unknown", () => {
    render(<StatusBar {...base} serverVersion={null} />);
    expect(screen.queryByText(/PostgreSQL/)).not.toBeInTheDocument();
  });
});

describe("StatusBar — SQLite", () => {
  it("names SQLite's version as SQLite and shows no TLS badge for a local file", () => {
    render(<StatusBar {...base} engine="sqlite" tlsMode="disabled" serverVersion="3.54.1" />);
    expect(screen.getByText(/SQLite 3\.54\.1/)).toBeInTheDocument();
    expect(screen.queryByText(/PostgreSQL/)).not.toBeInTheDocument();
    expect(screen.queryByText("plaintext")).not.toBeInTheDocument();
    expect(screen.queryByText(/🔒/)).not.toBeInTheDocument();
    expect(screen.getByText("local file")).toBeInTheDocument();
  });

  it("keeps PostgreSQL's label and TLS badge for a server", () => {
    render(<StatusBar {...base} engine="postgres" tlsMode="disabled" />);
    expect(screen.getByText(/PostgreSQL 18\.0/)).toBeInTheDocument();
    expect(screen.getByText("plaintext")).toBeInTheDocument();
  });
});

describe("StatusBar — open transaction warning", () => {
  beforeEach(() => vi.useFakeTimers().setSystemTime(new Date("2026-07-16T00:00:00Z")));
  afterEach(() => vi.useRealTimers());

  const at = (secondsAgo: number) => Date.now() - secondsAgo * 1000;

  it("stays quiet with no open transaction", () => {
    render(<StatusBar {...base} />);
    expect(screen.queryByText(/tx open/)).not.toBeInTheDocument();
  });

  it("counts seconds under a minute", () => {
    render(<StatusBar {...base} txOpenSince={at(42)} />);
    expect(screen.getByText("⚠ tx open 42s")).toBeInTheDocument();
  });

  it("ticks by itself while the transaction stays open", () => {
    render(<StatusBar {...base} txOpenSince={at(42)} />);
    act(() => void vi.advanceTimersByTime(1000));
    expect(screen.getByText("⚠ tx open 43s")).toBeInTheDocument();
  });

  it("switches to minutes and pads the seconds", () => {
    // "1m 5s" not "1m 5s" — zero-padding keeps the bar from jittering as the
    // number of glyphs changes.
    render(<StatusBar {...base} txOpenSince={at(65)} />);
    expect(screen.getByText("⚠ tx open 1m 05s")).toBeInTheDocument();
  });

  it("shows a long-running transaction in minutes", () => {
    render(<StatusBar {...base} txOpenSince={at(3600)} />);
    expect(screen.getByText("⚠ tx open 60m 00s")).toBeInTheDocument();
  });

  it("handles the exact minute boundary", () => {
    render(<StatusBar {...base} txOpenSince={at(60)} />);
    expect(screen.getByText("⚠ tx open 1m 00s")).toBeInTheDocument();
  });
});
