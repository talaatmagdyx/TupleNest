import { describe, it, expect } from "vitest";
import {
  batchRows,
  buildCreateTable,
  CsvStreamParser,
  buildInsert,
  checkRow,
  coerceCell,
  type InferredType,
  QUOTED_EMPTY,
  inferType,
  inferTypes,
  normalizeColumnName,
  normalizeHeader,
  parseCsv,
} from "./csv";

describe("parseCsv", () => {
  it("parses a simple file", () => {
    const t = parseCsv("a,b\n1,2\n3,4\n");
    expect(t.header).toEqual(["a", "b"]);
    expect(t.rows).toEqual([["1", "2"], ["3", "4"]]);
  });

  it("handles a missing trailing newline", () => {
    expect(parseCsv("a,b\n1,2").rows).toEqual([["1", "2"]]);
  });

  it("handles CRLF", () => {
    expect(parseCsv("a,b\r\n1,2\r\n").rows).toEqual([["1", "2"]]);
  });

  it("strips a UTF-8 BOM from the first header", () => {
    expect(parseCsv("﻿a,b\n1,2\n").header).toEqual(["a", "b"]);
  });

  it("keeps quoted commas", () => {
    expect(parseCsv('a,b\n"x,y",2\n').rows).toEqual([["x,y", "2"]]);
  });

  it("unescapes doubled quotes", () => {
    expect(parseCsv('a\n"say ""hi"""\n').rows).toEqual([['say "hi"']]);
  });

  it("keeps newlines inside quotes", () => {
    expect(parseCsv('a,b\n"line1\nline2",2\n').rows).toEqual([["line1\nline2", "2"]]);
  });

  it("keeps an empty quoted field distinct from an empty one", () => {
    // `""` is an empty string; a bare empty field is a missing value.
    expect(parseCsv('a,b,c\n"",2,\n').rows).toEqual([[QUOTED_EMPTY, "2", ""]]);
  });

  it("supports tabs as a delimiter", () => {
    expect(parseCsv("a\tb\n1\t2\n", "\t").rows).toEqual([["1", "2"]]);
  });

  it("returns an empty table for empty input", () => {
    expect(parseCsv("")).toEqual({ header: [], rows: [] });
  });
});

describe("inferType", () => {
  it("detects integers", () => expect(inferType(["1", "2", "-3"])).toBe("int8"));
  it("detects decimals", () => expect(inferType(["1.5", "2", "-0.25"])).toBe("numeric"));
  // PostgreSQL stores `1e5` as 100000: the file's text would not come back.
  it("keeps scientific notation as text", () => expect(inferType(["1e5", "2.5E-3"])).toBe("text"));
  it("detects booleans", () => expect(inferType(["true", "false"])).toBe("boolean"));
  it("detects dates", () => expect(inferType(["2024-01-01", "2024-12-31"])).toBe("date"));
  it("detects timestamps", () =>
    expect(inferType(["2024-01-01 10:00:00+00", "2024-06-01 12:30:00.5+05:30"])).toBe("timestamptz"));
  // No offset: stored as written in a `timestamp` column, no zone assumed.
  it("detects timestamps without a time zone", () =>
    expect(inferType(["2024-01-01 10:00:00", "2024-06-01 12:30:00.25"])).toBe("timestamp"));
  it("keeps a column that mixes offsets and none as text", () =>
    expect(inferType(["2024-01-01 10:00:00", "2024-01-01 10:00:00+00"])).toBe("text"));
  it("falls back to text on mixed input", () => expect(inferType(["1", "abc"])).toBe("text"));
  it("ignores empty cells when inferring", () => expect(inferType(["1", "", QUOTED_EMPTY, "2"])).toBe("int8"));
  it("uses text for an all-blank column", () => expect(inferType(["", "  "])).toBe("text"));

  // 0/1 is ambiguous; an integer reading loses less than a boolean one.
  it("prefers int8 over boolean for a 0/1 column", () => expect(inferType(["0", "1", "1"])).toBe("int8"));

  it("does not overflow int8 on a huge number", () => {
    expect(inferType(["123456789012345678901234567890"])).toBe("numeric");
  });

  it("infers per column", () => {
    const t = parseCsv("n,s,b\n1,x,true\n2,y,false\n");
    expect(inferTypes(t)).toEqual(["int8", "text", "boolean"]);
  });
});

describe("normalizeColumnName", () => {
  const fresh = () => new Set<string>();

  it("snake_cases a messy header", () => {
    expect(normalizeColumnName("First Name!", fresh())).toBe("first_name");
  });

  it("prefixes a leading digit", () => expect(normalizeColumnName("2024", fresh())).toBe("c_2024"));

  it("falls back for an empty header", () => expect(normalizeColumnName("   ", fresh())).toBe("column"));

  it("dedupes collisions", () => {
    expect(normalizeHeader(["Name", "name", "NAME"])).toEqual(["name", "name_2", "name_3"]);
  });

  it("truncates to the Postgres identifier limit", () => {
    expect(normalizeColumnName("x".repeat(80), fresh())).toHaveLength(63);
  });

  it("strips leading/trailing separators", () => {
    expect(normalizeColumnName("  --weird--  ", fresh())).toBe("weird");
  });
});

describe("coerceCell", () => {
  it("maps an empty cell to NULL", () => expect(coerceCell("", "text")).toBeNull());
  // Spaces are data in every column; `checkRow` refuses them in a typed one.
  it("passes a whitespace-only cell through", () => expect(coerceCell("   ", "int8")).toBe("   "));
  it("does not trim literals", () => expect(coerceCell(" 42 ", "int8")).toBe(" 42 "));
  it("preserves text spacing verbatim", () => expect(coerceCell("  hi  ", "text")).toBe("  hi  "));

  // Precision is the whole reason we bind text: 1e18 + small change cannot
  // survive an f64 round-trip, but the digits survive as text.
  it("keeps full precision of a big decimal", () => {
    const big = "12345678901234567890.12345678901234567890";
    expect(coerceCell(big, "numeric")).toBe(big);
  });

  it("passes bad input through so the server reports a real type error", () =>
    expect(coerceCell("abc", "int8")).toBe("abc"));
});

describe("buildCreateTable", () => {
  it("quotes identifiers and emits types", () => {
    const sql = buildCreateTable("public", "t", [
      { name: "id", type: "int8" },
      { name: "name", type: "text" },
    ]);
    expect(sql).toBe('CREATE TABLE "public"."t" (\n  "id" int8,\n  "name" text\n)');
  });

  it("escapes a quote in an identifier", () => {
    expect(buildCreateTable("public", 'ev"il', [{ name: "a", type: "text" }])).toContain('"ev""il"');
  });
});

describe("buildInsert", () => {
  const cols = [
    { name: "id", type: "int8" as const },
    { name: "name", type: "text" as const },
  ];

  // Values bind as text and are cast in SQL: tokio-postgres will not convert a
  // JS number to `numeric` or a string to `date`, so native binding fails.
  it("builds a multi-row parameterised insert with double casts", () => {
    const r = buildInsert("public", "t", cols, [
      ["1", "a"],
      ["2", "b"],
    ]);
    expect(r.sql).toBe(
      'INSERT INTO "public"."t" ("id", "name") VALUES ($1::text::int8, $2::text), ($3::text::int8, $4::text)'
    );
    expect(r.params).toEqual(["1", "a", "2", "b"]);
  });

  // Regression: a single `$1::int8` makes Postgres infer the parameter as int8
  // (verified: `PREPARE p AS SELECT $1::numeric` → parameter_types {numeric}),
  // so binding text fails. The ::text:: prefix pins it to text first.
  it("casts through text so the parameter is inferred as text", () => {
    const r = buildInsert(
      "public",
      "t",
      [
        { name: "d", type: "date" as const },
        { name: "n", type: "numeric" as const },
        { name: "b", type: "boolean" as const },
        { name: "ts", type: "timestamptz" as const },
        { name: "t", type: "timestamp" as const },
      ],
      [["2024-01-01", "1.50", "true", "2024-01-01 10:00", "2024-01-01 10:00:00"]]
    );
    expect(r.sql).toContain("$5::text::timestamp)");
    expect(r.sql).toContain("$1::text::date");
    expect(r.sql).toContain("$2::text::numeric");
    expect(r.sql).toContain("$3::text::boolean");
    expect(r.sql).toContain("$4::text::timestamptz");
    expect(r.params).toEqual(["2024-01-01", "1.50", "true", "2024-01-01 10:00", "2024-01-01 10:00:00"]);
  });

  it("does not double-cast a text column", () => {
    const r = buildInsert("public", "t", [{ name: "s", type: "text" as const }], [["x"]]);
    expect(r.sql).toContain("$1::text");
    expect(r.sql).not.toContain("::text::text");
  });

  it("never interpolates values", () => {
    const r = buildInsert("public", "t", cols, [["1", "'); drop table t; --"]]);
    expect(r.sql).not.toContain("drop table");
    expect(r.params[1]).toBe("'); drop table t; --");
  });

  it("binds missing cells as NULL", () => {
    const r = buildInsert("public", "t", cols, [["1"]]);
    expect(r.params).toEqual(["1", null]);
  });

  it("throws rather than emit an empty insert", () => {
    expect(() => buildInsert("public", "t", cols, [])).toThrow(/no rows/i);
  });
});

describe("CsvStreamParser — the same file, delivered in pieces", () => {
  /** Feed `text` one character at a time: the most hostile chunking possible,
   *  so every boundary case is exercised at once. */
  const byChar = (text: string, delimiter = ",") => {
    const p = new CsvStreamParser(delimiter);
    const rows: string[][] = [];
    for (const ch of text) rows.push(...p.push(ch));
    rows.push(...p.end());
    return rows;
  };

  /** Split at one specific index — for pinning a named boundary. */
  const splitAt = (text: string, at: number, delimiter = ",") => {
    const p = new CsvStreamParser(delimiter);
    const rows = [...p.push(text.slice(0, at)), ...p.push(text.slice(at))];
    rows.push(...p.end());
    return rows;
  };

  const SAMPLES = [
    "a,b\n1,2\n",
    "a,b\n1,2", // no trailing newline
    'name,note\n"Ann","said ""hi"""\n', // escaped quotes
    'a,b\n"multi\nline",2\n', // newline inside a quoted field
    'a,b\n"has,comma",2\n', // delimiter inside a quoted field
    "a,b\r\n1,2\r\n", // CRLF
    '﻿a,b\n1,2\n', // BOM
    'a,b\n"",2\n', // empty quoted field
    'a,b\n"trailing space ",2\n',
  ];

  it("gives the same answer as parsing the whole string, however it is chopped", () => {
    for (const text of SAMPLES) {
      const whole = parseCsv(text);
      const expected = [whole.header, ...whole.rows];
      expect(byChar(text), `char-by-char: ${JSON.stringify(text)}`).toEqual(expected);
      for (let at = 0; at <= text.length; at++) {
        expect(splitAt(text, at), `split at ${at}: ${JSON.stringify(text)}`).toEqual(expected);
      }
    }
  });

  it("keeps an escaped quote intact when the boundary falls between its two characters", () => {
    // The case the whole-string parser could never hit: chunk one ends on the
    // first `"` of a `""` pair, so the parser cannot yet know whether the
    // field closed or an escaped quote began.
    const text = 'a\n"x""y"\n';
    const at = text.indexOf('""') + 1;
    expect(splitAt(text, at)).toEqual([["a"], ['x"y']]);
  });

  it("holds back a row until the chunk that finishes it", () => {
    const p = new CsvStreamParser();
    expect(p.push("a,b\n1,")).toEqual([["a", "b"]]); // only the completed row
    expect(p.push("2\n")).toEqual([["1", "2"]]);
    expect(p.end()).toEqual([]);
  });

  it("emits the last row from end() when the file has no trailing newline", () => {
    const p = new CsvStreamParser();
    expect(p.push("a\n1")).toEqual([["a"]]);
    expect(p.end()).toEqual([["1"]]);
  });

  it("strips the BOM only once, not from every chunk", () => {
    const p = new CsvStreamParser();
    expect(p.push("﻿a,b\n")).toEqual([["a", "b"]]);
    // A BOM mid-file is a real character and must survive.
    expect(p.push("﻿x,y\n")).toEqual([["﻿x", "y"]]);
  });

  it("handles a quoted field spanning three chunks", () => {
    const p = new CsvStreamParser();
    expect(p.push('a\n"one ')).toEqual([["a"]]);
    expect(p.push("two ")).toEqual([]);
    expect(p.push('three"\n')).toEqual([["one two three"]]);
  });

  it("respects a non-comma delimiter across chunks", () => {
    const p = new CsvStreamParser(";");
    expect(p.push("a;b\n1;")).toEqual([["a", "b"]]);
    expect(p.push("2\n")).toEqual([["1", "2"]]);
  });
});

describe("import limits PostgreSQL enforces", () => {
  it("keeps every batch under the 65535 bind-parameter limit", () => {
    // 132 columns × 500 rows = 66,000 parameters: every batch used to fail.
    for (const cols of [1, 10, 131, 132, 500, 1600, 65535, 70000]) {
      const rows = batchRows(cols);
      expect(rows).toBeGreaterThanOrEqual(1);
      if (cols <= 65535) expect(rows * cols).toBeLessThanOrEqual(65535);
    }
    expect(batchRows(10)).toBe(500);
  });

  it("keeps a de-duplicated name within 63 bytes, so PostgreSQL does not merge them", () => {
    const long = "a".repeat(80);
    const names = normalizeHeader([long, long, long]);
    expect(new Set(names).size).toBe(3);
    for (const n of names) expect(n.length).toBeLessThanOrEqual(63);
    // The first 63 bytes must differ too — that is what the server compares.
    expect(new Set(names.map((n) => n.slice(0, 63))).size).toBe(3);
  });
});

describe("empty string versus NULL, as COPY … CSV reads them", () => {
  it("writes '' for a quoted empty text cell and NULL for a bare one", () => {
    expect(coerceCell(QUOTED_EMPTY, "text")).toBe("");
    expect(coerceCell("", "text")).toBeNull();
    // Spaces in a text cell are data, not a blank.
    expect(coerceCell("   ", "text")).toBe("   ");
  });
  it("reads an empty cell as NULL in a typed column, and keeps spaces", () => {
    expect(coerceCell(QUOTED_EMPTY, "int8")).toBeNull();
    expect(coerceCell("", "numeric")).toBeNull();
    expect(coerceCell("  ", "numeric")).toBe("  ");
    expect(coerceCell(" 42 ", "int8")).toBe(" 42 ");
  });
  it("does not let quoted empties spoil type inference", () => {
    expect(inferType(["1", QUOTED_EMPTY, "3"])).toBe("int8");
  });
});

// Audit TN-023: four ways an import changed or invented data without a word.
describe("CSV import integrity (TN-023)", () => {
  describe("leading zeros", () => {
    it("keeps a column of zero-padded codes as text", () => {
      expect(inferType(["007", "042", "100"])).toBe("text");
      expect(inferType(["02134", "90210"])).toBe("text");
      expect(inferType(["-007"])).toBe("text");
      expect(inferType(["00.50", "1.25"])).toBe("text");
    });
    it("still reads ordinary numbers as numbers", () => {
      expect(inferType(["0", "7", "-12", "100"])).toBe("int8");
      expect(inferType(["0.5", "-0.25", "1.50"])).toBe("numeric");
      expect(inferType(["0", "0.0"])).toBe("numeric");
    });
    it("one padded value is enough to keep the whole column text", () => {
      expect(inferType(["1", "2", "03"])).toBe("text");
    });
    it("writes the padded value as it was read", () => {
      const cols = [{ name: "zip", type: inferType(["02134"]) }];
      expect(buildInsert("public", "t", cols, [["02134"]]).params).toEqual(["02134"]);
    });
  });

  describe("blank lines", () => {
    it("are not rows", () => {
      const t = parseCsv("a,b\n1,2\n\n3,4\n\n\n");
      expect(t.rows).toEqual([["1", "2"], ["3", "4"]]);
    });
    it("are not rows with CRLF endings either", () => {
      expect(parseCsv("a,b\r\n1,2\r\n\r\n3,4\r\n").rows).toEqual([["1", "2"], ["3", "4"]]);
    });
    it("are counted, so the import can say how many it passed over", () => {
      const p = new CsvStreamParser();
      p.push("a\n\n1\n");
      p.push("\n\n2\n");
      p.end();
      expect(p.blankLines).toBe(3);
    });
    it("a blank line split across two chunks is still one blank line", () => {
      const p = new CsvStreamParser();
      const rows = [...p.push("a\r"), ...p.push("\n\r"), ...p.push("\n1\n"), ...p.end()];
      expect(rows).toEqual([["a"], ["1"]]);
      expect(p.blankLines).toBe(1);
    });
    it("keeps a line that holds a value: an empty string, a delimiter, or spaces", () => {
      expect(parseCsv('a\n""\n').rows).toEqual([[QUOTED_EMPTY]]);
      expect(parseCsv("a,b\n,\n").rows).toEqual([["", ""]]);
      expect(parseCsv("a\n  \n").rows).toEqual([["  "]]);
    });
    it("keeps a newline inside a quoted value", () => {
      expect(parseCsv('a\n"x\n\ny"\n').rows).toEqual([["x\n\ny"]]);
    });
  });

  describe("a quote that never closes", () => {
    it("is an error that names the line it opened on", () => {
      const p = new CsvStreamParser();
      p.push('id,note\n1,fine\n2,"oops\n3,more\n4,more\n');
      expect(() => p.end()).toThrow(/starts on line 3 is never closed/);
    });
    it("counts lines inside earlier quoted values", () => {
      const p = new CsvStreamParser();
      p.push('a\n"two\nlines"\n"open');
      expect(() => p.end()).toThrow(/line 4/);
    });
    it("parseCsv throws too, rather than returning the swallowed rows", () => {
      expect(() => parseCsv('a\n"never closed\n1\n2\n')).toThrow(/never closed/);
    });
    it("a closing quote as the very last character is closed", () => {
      const p = new CsvStreamParser();
      expect([...p.push('a\n"x"'), ...p.end()]).toEqual([["a"], ["x"]]);
    });
    it("a closing quote that ends one chunk is closed", () => {
      const p = new CsvStreamParser();
      expect([...p.push('a\n"x"'), ...p.push("\n"), ...p.end()]).toEqual([["a"], ["x"]]);
    });
    it("an escaped quote at the end leaves the field open", () => {
      const p = new CsvStreamParser();
      p.push('a\n"x""');
      expect(() => p.end()).toThrow(/line 2 is never closed/);
    });
  });

  // TN-036. The import dialog infers types from the first 500 rows and casts
  // every later row to them with `$n::text::<type>`. PostgreSQL accepts some
  // values that do not fit and changes them: `'007'::int8` is 7,
  // `'2024-03-01 10:30'::date` drops the time.
  describe("beyond the rows the types are inferred from", () => {
    const file = (filler: string, late: string) =>
      parseCsv(["v", ...Array.from({ length: 500 }, () => filler), late].join("\n"));

    it("TN-036: a padded code after row 500 keeps the column text", () => {
      expect(inferTypes(file("7", "007"))).toEqual(["text"]);
    });

    it("TN-036: a timestamp after row 500 does not leave the column a date", () => {
      expect(inferTypes(file("2024-03-01", "2024-03-01 10:30"))).not.toEqual(["date"]);
    });

    // The dialog only ever holds a 500-row sample, so inference alone cannot
    // see a late row. Every row is checked against the chosen type as it is
    // imported, and one that would be changed by the cast stops the import.
    const cols = (type: InferredType) => [{ name: "v", type }];
    it.each([
      ["leading zeros in an int8 column", "int8", "007"],
      ["a decimal in an int8 column", "int8", "1.5"],
      ["leading zeros in a numeric column", "numeric", "007.5"],
      ["a timestamp in a date column", "date", "2024-03-01 10:30"],
      ["a bare date in a timestamptz column", "timestamptz", "2024-03-01"],
      ["a boolean in an int8 column", "int8", "true"],
      ["a number in a boolean column", "boolean", "2"],
    ] as const)("refuses %s, naming the row and column", (_, type, value) => {
      expect(() => checkRow([value], cols(type), 501)).toThrow(/row 501.*"v"/s);
    });

    it.each([
      ["int8", "7"],
      ["numeric", "1.50"],
      ["numeric", "7"],
      ["boolean", "true"],
      ["boolean", "false"],
      ["date", "2024-03-01"],
      ["timestamptz", "2024-03-01 10:30:00+00"],
      ["text", "007"],
      ["text", " 7 "],
    ] as const)("accepts %s %j", (type, value) => {
      expect(() => checkRow([value], cols(type), 501)).not.toThrow();
    });

    it("accepts an empty cell in any column: it is NULL, not a changed value", () => {
      for (const type of ["int8", "numeric", "boolean", "date", "timestamptz", "timestamp", "text"] as const) {
        expect(() => checkRow([""], cols(type), 501)).not.toThrow();
        expect(() => checkRow([QUOTED_EMPTY], cols(type), 501)).not.toThrow();
        expect(() => checkRow([], cols(type), 501)).not.toThrow();
      }
    });

    it("mixed int and float infers numeric over the whole table", () => {
      expect(inferTypes(file("7", "7.5"))).toEqual(["numeric"]);
    });

    it("a boolean after ints infers text over the whole table", () => {
      expect(inferTypes(file("7", "true"))).toEqual(["text"]);
    });

    it("an empty cell after ints keeps the column int8", () => {
      expect(inferTypes(file("7", '""'))).toEqual(["int8"]);
    });
  });
});

// A value PostgreSQL accepts but stores in another form — `yes` as true, `1e3`
// as 1000, ` 7 ` as 7 — is a changed value. A typed column takes only the
// form the server would give back; everything else is text, or refused.
describe("only canonical forms are stored as a type", () => {
  const cols = (type: InferredType) => [{ name: "v", type }];

  it.each([
    ["boolean", ["yes", "no"]],
    ["boolean", ["Y", "N"]],
    ["boolean", ["on", "off"]],
    ["boolean", ["true", "yes"]],
    ["boolean", ["TRUE", "False"]],
    ["boolean", ["t", "f"]],
    ["int8", ["+5"]],
    ["int8", ["-0"]],
    ["int8", [" 7 "]],
    ["int8", ["1", "  ", "2"]],
    ["numeric", ["1e3"]],
    ["numeric", ["+5.5"]],
    ["numeric", [".5"]],
    ["numeric", ["10."]],
    ["numeric", ["-0.0"]],
    ["numeric", [" 1.5"]],
    ["date", [" 2024-03-01"]],
    ["timestamptz", ["2024-03-01T10:30:00+00"]],
    ["timestamp", ["2024-03-01 10:30"]],
    ["timestamp", ["2024-03-01T10:30:00"]],
    ["timestamp", ["2024-03-01 10:30:00.500"]],
    ["timestamptz", ["2024-03-01 10:30:00Z"]],
    ["timestamptz", ["2024-03-01 10:30+00"]],
    ["timestamptz", ["2024-03-01 10:30:00.500+00"]],
    ["timestamptz", ["2024-03-01 10:30:00.1234567+00"]],
    ["timestamptz", ["2024-03-01 10:30:00+05:00"]],
  ] as const)("a column that would be %s, of %j, infers text", (_, values) => {
    expect(inferType([...values])).toBe("text");
  });

  it.each([
    ["boolean", "yes"],
    ["boolean", "Y"],
    ["boolean", "on"],
    ["boolean", "1"],
    ["boolean", "TRUE"],
    ["int8", " 7 "],
    ["int8", "+5"],
    ["int8", "-0"],
    ["int8", "  "],
    ["numeric", "1e3"],
    ["numeric", "+5"],
    ["numeric", ".5"],
    ["date", "2024-03-01 "],
    ["timestamptz", "2024-03-01 10:30"],
    ["timestamptz", "2024-03-01T10:30:00Z"],
    ["timestamp", "2024-03-01 10:30:00+00"],
    ["timestamp", "2024-03-01 10:30"],
    ["timestamp", "2024-03-01T10:30:00"],
  ] as const)("a column the user set to %s refuses %j, naming the row", (type, value) => {
    expect(() => checkRow([value], cols(type), 7)).toThrow(/row 7.*"v"/s);
  });

  it.each([
    ["int8", "-12"],
    ["numeric", "-0.5"],
    ["numeric", "123456789012345678901234567890.10"],
    ["timestamptz", "2024-03-01 10:30:00.123456-03:30"],
    ["timestamptz", "2024-03-01 10:30:00+05"],
    ["timestamp", "2024-03-01 10:30:00"],
    ["timestamp", "2024-03-01 10:30:00.123456"],
  ] as const)("a column set to %s accepts %j", (type, value) => {
    expect(() => checkRow([value], cols(type), 7)).not.toThrow();
  });
});
