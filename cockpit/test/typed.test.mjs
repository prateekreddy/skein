import { test } from "node:test";
import assert from "node:assert/strict";
import { keptAddress } from "../src/typed.mjs";

// Broken by: any address kept whatever it holds, which stores the token of `https://<token>@host`.
test("an address is kept only where it can hold no credential, whole or half typed", () => {
  for (const ok of ["https://github.com/acme/web.git", "https://plane.example.com", "http://localhost:3000/x", "https://git.example.com:8443/a/b",
    "git@github.com:acme/web.git", "ssh://me@mini.local", "ssh://git@github.com/acme/web"]) assert.equal(keptAddress(ok), ok);
  assert.equal(keptAddress(" https://github.com/acme/web "), "https://github.com/acme/web");
  for (const no of ["", "https://", "https://ghp_secret", "https://ghp_secret@github.com/acme/web", "https://me:ghp_secret", "https://me:ghp_secret@github.com/acme/web",
    "ssh://me:secret@host.example/x", "https://git.example.com/a?private_token=secret", "https://git.example.com/a#secret", "ghp_secret", "skein-pair://host.example/code"]) {
    assert.equal(keptAddress(no), "", no);
  }
});
