import { describe, expect, it } from "vitest";
import { isSmallModel, parseParameterSize, sizeFromName, wantsLargeModel } from "./modelSize";

const ollama = (model: string, parameterSize?: string | null) => ({ provider: "ollama" as const, model, parameterSize });

describe("small-model detection", () => {
  it("reads a parameter count from the name or tag", () => {
    expect(sizeFromName("qwen2.5:0.5b")).toBe(0.5);
    expect(sizeFromName("llama3.2:1b")).toBe(1);
    expect(sizeFromName("qwen2.5-coder:1.5b")).toBe(1.5);
    expect(sizeFromName("qwen2.5-0.5b")).toBe(0.5);
    expect(sizeFromName("qwen:1.8b")).toBe(1.8);
    expect(sizeFromName("llama3.2:1b-instruct-q4_K_M")).toBe(1);
    expect(sizeFromName("smollm:135m")).toBeCloseTo(0.135);
    expect(sizeFromName("qwen2.5:7b")).toBe(7);
    expect(sizeFromName("qwen2.5")).toBeNull();
    expect(sizeFromName("llama3.2:latest")).toBeNull();
    expect(sizeFromName("mixtral:8x7b")).toBeNull();
  });

  it("calls only very small Ollama models small", () => {
    for (const m of ["qwen2.5:0.5b", "llama3.2:1b", "qwen2.5:1.5b", "x-0.5b", "qwen:1.8b"]) {
      expect(isSmallModel(ollama(m)), m).toBe(true);
    }
    for (const m of ["qwen2.5:7b", "llama3.1:8b", "llama3.2", "llama3.2:latest", "gpt-oss:120b", "phi3:3b"]) {
      expect(isSmallModel(ollama(m)), m).toBe(false);
    }
    // Claude is never "small", whatever its name.
    expect(isSmallModel({ provider: "claudecode", model: "haiku" })).toBe(false);
    expect(isSmallModel({ provider: "anthropic", model: "claude-haiku-1b" })).toBe(false);
  });

  it("prefers the size Ollama listed over the name", () => {
    expect(parseParameterSize("494.03M")).toBeCloseTo(0.494);
    expect(parseParameterSize("7.6B")).toBe(7.6);
    expect(parseParameterSize("big")).toBeNull();
    expect(isSmallModel(ollama("llama3.2:latest", "3.2B"))).toBe(false);
    expect(isSmallModel(ollama("mine:latest", "1.2B"))).toBe(true);
    // A listed size wins over what the name seems to say.
    expect(isSmallModel(ollama("odd:1b", "8.0B"))).toBe(false);
    // An unreadable listed size falls back to the name.
    expect(isSmallModel(ollama("qwen2.5:0.5b", "?"))).toBe(true);
  });

  it("asks for a larger model on a plan or a long Explain only", () => {
    expect(wantsLargeModel("explainPlan", "select 1")).toBe(true);
    expect(wantsLargeModel("explain", "select 1")).toBe(false);
    expect(wantsLargeModel("explain", "select 1\n".repeat(30))).toBe(true);
    expect(wantsLargeModel("explain", `select ${"x, ".repeat(400)}1`)).toBe(true);
    expect(wantsLargeModel("chat", "select 1\n".repeat(30))).toBe(false);
    expect(wantsLargeModel("fix", null)).toBe(false);
  });
});
