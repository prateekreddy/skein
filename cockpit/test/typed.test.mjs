import { test } from "node:test";
import assert from "node:assert/strict";
import { keptAddress } from "../src/typed.mjs";

// Broken by: any address kept whatever it holds, which stores the token of `https://<token>@host`.
test("an address is kept only where it can hold no credential, whole or half typed", () => {
  for (const ok of ["https://github.com/acme/web.git", "https://plane.example.com", "http://localhost:3000/x", "https://git.example.com:8443/a/b",
    "git@github.com:acme/web.git", "ssh://git@github.com/acme/web"]) assert.equal(keptAddress(ok), ok);
  assert.equal(keptAddress("https://github.com/acme/web "), "https://github.com/acme/web ");
  const T = "typed-secret";
  for (const no of ["", "https://", `https://${T}`, `https://${T}@github.com/acme/web`, `https://${T}:${T}`, `https://${T}:${T}@github.com/acme/web`,
    `ssh://git:${T}@github.com/x`, "https://git.example.com/a?private_token=secret", "https://git.example.com/a#secret", T, "skein-pair://host.example/code"]) {
    assert.equal(keptAddress(no), "", no);
  }
});
