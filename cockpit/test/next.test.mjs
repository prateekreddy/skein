// The cockpit's page (`src/web/next/`, served at `/`), as text: what nothing that imports
// `cockpit/src` is in a position to check.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import { readFileSync } from "node:fs";

const read = rel => readFileSync(new URL(`../../${rel}`, import.meta.url), "utf8");

