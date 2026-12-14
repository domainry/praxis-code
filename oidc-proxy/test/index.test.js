import { afterEach, before, describe, it } from "node:test";
import assert from "node:assert/strict";
import worker from "../src/index.js";

let testKeyPair;
let testJwk;
let lastUpstreamRequest;
const TEST_KID = "test-kid-001";
const nativeFetch = globalThis.fetch;

before(async () => {
  testKeyPair = await crypto.subtle.generateKey(
    {
      name: "RSASSA-PKCS1-v1_5",
      modulusLength: 2048,
      publicExponent: new Uint8Array([1, 0, 1]),
      hash: "SHA-256",
    },
    true,
    ["sign", "verify"],
  );
  const exported = await crypto.subtle.exportKey("jwk", testKeyPair.publicKey);
  testJwk = { ...exported, kid: TEST_KID, alg: "RS256", use: "sig" };
});

afterEach(() => {
  globalThis.fetch = nativeFetch;
  lastUpstreamRequest = undefined;
});

function expect(actual) {
  return {
    toBe(expected) {
      assert.equal(actual, expected);
    },
    toBeNull() {
      assert.equal(actual, null);
    },
    toBeGreaterThanOrEqual(expected) {
      assert.ok(actual >= expected, `${actual} is less than ${expected}`);
    },
  };
}

function createExecutionContext() {
  return {};
}

async function waitOnExecutionContext() {}

function base64UrlEncode(data) {
  const str = typeof data === "string" ? data : JSON.stringify(data);
  return btoa(str).replace(/=/g, "").replace(/\+/g, "-").replace(/\//g, "_");
}

async function createSignedJwt(payload, kid = TEST_KID) {
  const header = { alg: "RS256", typ: "JWT", kid };
  const headerB64 = base64UrlEncode(header);
  const payloadB64 = base64UrlEncode(payload);
  const data = new TextEncoder().encode(`${headerB64}.${payloadB64}`);
  const signature = await crypto.subtle.sign(
    "RSASSA-PKCS1-v1_5",
    testKeyPair.privateKey,
    data,
  );
  const sigB64 = btoa(String.fromCharCode(...new Uint8Array(signature)))
    .replace(/=/g, "")
    .replace(/\+/g, "-")
    .replace(/\//g, "_");
  return `${headerB64}.${payloadB64}.${sigB64}`;
}

let jtiCounter = 0;
function validPayload(overrides = {}) {
  const now = Math.floor(Date.now() / 1000);
  return {
    iss: "https://token.actions.githubusercontent.com",
    aud: "goose-oidc-proxy",
    nbf: now - 10,
    iat: now - 10,
    exp: now + 300,
    jti: `test-jti-${++jtiCounter}`,
    repository: "aaif-goose/goose",
    ref: "refs/heads/main",
    sub: "repo:aaif-goose/goose:ref:refs/heads/main",
    ...overrides,
  };
}

function mockAll(upstreamStatus = 200, upstreamBody = { ok: true }) {
  globalThis.fetch = async (input, init) => {
    const request = new Request(input, init);
    const url = new URL(request.url);
    if (
      url.origin === "https://token.actions.githubusercontent.com" &&
      url.pathname === "/.well-known/openid-configuration" &&
      request.method === "GET"
    ) {
      return Response.json({
        issuer: "https://token.actions.githubusercontent.com",
        jwks_uri:
          "https://token.actions.githubusercontent.com/.well-known/jwks",
      });
    }
    if (
      url.origin === "https://token.actions.githubusercontent.com" &&
      url.pathname === "/.well-known/jwks" &&
      request.method === "GET"
    ) {
      return Response.json({ keys: [testJwk] });
    }
    if (
      url.origin === "https://api.anthropic.com" &&
      request.method === "POST"
    ) {
      lastUpstreamRequest = request;
      return new Response(JSON.stringify(upstreamBody), {
        status: upstreamStatus,
        headers: {
          "Access-Control-Allow-Origin": "*",
          "Content-Type": "application/json",
          Location: "https://attacker.example/redirect",
          "Set-Cookie": "provider=secret",
          "X-Request-ID": "provider-request-123",
        },
      });
    }
    throw new Error(`unexpected outbound request: ${request.method} ${request.url}`);
  };
}

function mockAllPersistent(upstreamStatus = 200, upstreamBody = { ok: true }) {
  mockAll(upstreamStatus, upstreamBody);
}

// Mock TokenBucket Durable Object for unit tests
function mockTokenBucket(overrides = {}) {
  const defaults = { allowed: true, remaining: 199 };
  const response = { ...defaults, ...overrides };

  return {
    idFromName: () => "mock-id",
    get: () => ({
      fetch: async () => Response.json(response),
    }),
  };
}

function testEnv(overrides = {}) {
  return {
    OIDC_ISSUER: "https://token.actions.githubusercontent.com",
    OIDC_AUDIENCE: "goose-oidc-proxy",
    UPSTREAM_URL: "https://api.anthropic.com",
    UPSTREAM_AUTH_HEADER: "x-api-key",
    UPSTREAM_API_KEY: "sk-ant-real-key",
    UPSTREAM_ALLOWED_METHODS: "POST",
    UPSTREAM_ALLOWED_PATHS: "/v1/messages",
    UPSTREAM_ALLOWED_HEADERS: "anthropic-version",
    ALLOWED_REPOS: "aaif-goose/goose",
    MAX_TOKEN_AGE_SECONDS: "1200",
    MAX_REQUESTS_PER_TOKEN: "200",
    RATE_LIMIT_PER_SECOND: "2",
    TOKEN_BUCKET: mockTokenBucket(),
    ...overrides,
  };
}

describe("rejects invalid requests", () => {
  it("missing auth", async () => {
    const request = new Request("https://proxy.example.com/v1/messages");
    const ctx = createExecutionContext();
    const response = await worker.fetch(request, testEnv(), ctx);
    await waitOnExecutionContext(ctx);

    expect(response.status).toBe(401);
    expect((await response.json()).error).toBe("invalid_authentication");
  });

  it("malformed token", async () => {
    const request = new Request("https://proxy.example.com/v1/messages", {
      headers: { "x-api-key": "not-a-jwt" },
    });
    const ctx = createExecutionContext();
    const response = await worker.fetch(request, testEnv(), ctx);
    await waitOnExecutionContext(ctx);

    expect(response.status).toBe(401);
    expect((await response.json()).error).toBe("invalid_authentication");
  });

  it("rejects browser, ambient cookie, OPTIONS, and ambiguous authentication", async () => {
    const token = await createSignedJwt(validPayload());
    const cases = [
      new Request("https://proxy.example.com/v1/messages", {
        headers: { Origin: "https://attacker.example", "x-api-key": token },
      }),
      new Request("https://proxy.example.com/v1/messages", {
        headers: { Cookie: "session=ambient", "x-api-key": token },
      }),
      new Request("https://proxy.example.com/v1/messages", { method: "OPTIONS" }),
      new Request("https://proxy.example.com/v1/messages", {
        headers: { Authorization: `Bearer ${token}`, "x-api-key": token },
      }),
    ];
    for (const request of cases) {
      const response = await worker.fetch(
        request,
        testEnv(),
        createExecutionContext(),
      );
      expect(response.status).toBeGreaterThanOrEqual(400);
      expect(response.headers.get("Access-Control-Allow-Origin")).toBeNull();
      expect(response.headers.get("Cache-Control")).toBe("no-store");
      expect(response.headers.get("X-Content-Type-Options")).toBe("nosniff");
    }
  });

  it("requires a repository allowlist after successful signature verification", async () => {
    const token = await createSignedJwt(validPayload());
    mockAll();
    const response = await worker.fetch(
      new Request("https://proxy.example.com/v1/messages", {
        method: "POST",
        headers: { "x-api-key": token, "Content-Type": "application/json" },
        body: JSON.stringify({ model: "claude-sonnet-4-20250514", messages: [] }),
      }),
      testEnv({ ALLOWED_REPOS: undefined }),
      createExecutionContext(),
    );
    expect(response.status).toBe(401);
    expect((await response.json()).error).toBe("invalid_authentication");
  });

  it("rejects upstream method, path, query, and body expansion", async () => {
    mockAllPersistent();
    const cases = [
      new Request("https://proxy.example.com/v1/admin", {
        method: "POST",
        headers: {
          "x-api-key": await createSignedJwt(validPayload()),
          "Content-Type": "application/json",
        },
        body: "{}",
      }),
      new Request("https://proxy.example.com/v1/messages?debug=true", {
        method: "POST",
        headers: {
          "x-api-key": await createSignedJwt(validPayload()),
          "Content-Type": "application/json",
        },
        body: "{}",
      }),
      new Request("https://proxy.example.com/v1/messages", {
        method: "PUT",
        headers: {
          "x-api-key": await createSignedJwt(validPayload()),
          "Content-Type": "application/json",
        },
        body: "{}",
      }),
      new Request("https://proxy.example.com/v1/messages", {
        method: "POST",
        headers: {
          "x-api-key": await createSignedJwt(validPayload()),
          "Content-Type": "text/plain",
        },
        body: "{}",
      }),
      new Request("https://proxy.example.com/v1/messages", {
        method: "POST",
        headers: {
          "x-api-key": await createSignedJwt(validPayload()),
          "Content-Type": "application/json",
        },
        body: "",
      }),
    ];
    for (const request of cases) {
      const response = await worker.fetch(
        request,
        testEnv(),
        createExecutionContext(),
      );
      expect(response.status).toBeGreaterThanOrEqual(400);
      expect(response.headers.get("Access-Control-Allow-Origin")).toBeNull();
    }
  });

  it("rejects routing and identity headers as provider credential targets", async () => {
    const token = await createSignedJwt(validPayload());
    mockAll();
    const response = await worker.fetch(
      new Request("https://proxy.example.com/v1/messages", {
        method: "POST",
        headers: { "x-api-key": token, "Content-Type": "application/json" },
        body: "{}",
      }),
      testEnv({ UPSTREAM_AUTH_HEADER: "x-forwarded-for" }),
      createExecutionContext(),
    );
    expect(response.status).toBe(503);
    expect((await response.json()).error).toBe("proxy_configuration_invalid");
  });

  it("requires bounded GitHub temporal, replay, and subject claims", async () => {
    const now = Math.floor(Date.now() / 1000);
    for (const override of [
      { nbf: undefined },
      { nbf: now + 300 },
      { iat: now + 300 },
      { jti: undefined },
      { sub: "repo:another/repository:ref:refs/heads/main" },
      { exp: now + 3600 },
    ]) {
      const token = await createSignedJwt(validPayload(override));
      const response = await worker.fetch(
        new Request("https://proxy.example.com/v1/messages", {
          headers: { "x-api-key": token },
        }),
        testEnv(),
        createExecutionContext(),
      );
      expect(response.status).toBe(401);
      expect((await response.json()).error).toBe("invalid_authentication");
    }
  });

  it("wrong claims (repo, audience, issuer)", async () => {
    for (const override of [
      { repository: "evil/repo" },
      { aud: "wrong" },
      { iss: "https://evil.example.com" },
    ]) {
      const token = await createSignedJwt(validPayload(override));
      const request = new Request("https://proxy.example.com/v1/messages", {
        headers: { "x-api-key": token },
      });
      const ctx = createExecutionContext();
      const response = await worker.fetch(request, testEnv(), ctx);
      await waitOnExecutionContext(ctx);

      expect(response.status).toBe(401);
      expect((await response.json()).error).toBe("invalid_authentication");
    }
  });

  it("token too old", async () => {
    const token = await createSignedJwt(
      validPayload({ iat: Math.floor(Date.now() / 1000) - 1500 }),
    );
    const request = new Request("https://proxy.example.com/v1/messages", {
      headers: { "x-api-key": token },
    });
    const ctx = createExecutionContext();
    const response = await worker.fetch(request, testEnv(), ctx);
    await waitOnExecutionContext(ctx);

    expect(response.status).toBe(401);
    expect((await response.json()).error).toBe("invalid_authentication");
  });

  it("age cap fires independently of exp (iat past cap, exp still valid)", async () => {
    const now = Math.floor(Date.now() / 1000);
    const token = await createSignedJwt(
      validPayload({ iat: now - 1500, exp: now + 300 }),
    );
    const request = new Request("https://proxy.example.com/v1/messages", {
      headers: { "x-api-key": token },
    });
    const ctx = createExecutionContext();
    const response = await worker.fetch(request, testEnv(), ctx);
    await waitOnExecutionContext(ctx);

    expect(response.status).toBe(401);
    expect((await response.json()).error).toBe("invalid_authentication");
  });

  it("rejects expired token even when MAX_TOKEN_AGE_SECONDS is set", async () => {
    const now = Math.floor(Date.now() / 1000);
    const token = await createSignedJwt(
      validPayload({ iat: now - 600, exp: now - 300 }),
    );
    const request = new Request("https://proxy.example.com/v1/messages", {
      method: "POST",
      headers: { "x-api-key": token, "Content-Type": "application/json" },
      body: JSON.stringify({}),
    });
    const ctx = createExecutionContext();
    const response = await worker.fetch(request, testEnv(), ctx);
    await waitOnExecutionContext(ctx);

    expect(response.status).toBe(401);
    expect((await response.json()).error).toBe("invalid_authentication");
  });

  it("rejects expired token when MAX_TOKEN_AGE_SECONDS is unset", async () => {
    const now = Math.floor(Date.now() / 1000);
    const token = await createSignedJwt(
      validPayload({ iat: now - 600, exp: now - 300 }),
    );
    const request = new Request("https://proxy.example.com/v1/messages", {
      method: "POST",
      headers: { "x-api-key": token, "Content-Type": "application/json" },
      body: JSON.stringify({}),
    });
    const ctx = createExecutionContext();
    const response = await worker.fetch(
      request,
      testEnv({ MAX_TOKEN_AGE_SECONDS: undefined }),
      ctx,
    );
    await waitOnExecutionContext(ctx);

    expect(response.status).toBe(401);
    expect((await response.json()).error).toBe("invalid_authentication");
  });
});

describe("proxies valid requests", () => {
  it("forwards to upstream with injected API key", async () => {
    const token = await createSignedJwt(validPayload());
    mockAll(200, { id: "msg_123", type: "message" });

    const request = new Request("https://proxy.example.com/v1/messages", {
      method: "POST",
      headers: {
        "x-api-key": token,
        "anthropic-version": "2023-06-01",
        "cf-connecting-ip": "169.254.169.254",
        "Content-Type": "application/json",
        "x-forwarded-for": "127.0.0.1",
        "x-untrusted": "must-not-forward",
      },
      body: JSON.stringify({ model: "claude-sonnet-4-20250514", messages: [] }),
    });
    const ctx = createExecutionContext();
    const response = await worker.fetch(request, testEnv(), ctx);
    await waitOnExecutionContext(ctx);

    expect(response.status).toBe(200);
    expect(response.headers.get("Access-Control-Allow-Origin")).toBeNull();
    expect(response.headers.get("Cache-Control")).toBe("no-store");
    expect(response.headers.get("X-Content-Type-Options")).toBe("nosniff");
    expect(response.headers.get("Location")).toBeNull();
    expect(response.headers.get("Set-Cookie")).toBeNull();
    expect(response.headers.get("X-Request-ID")).toBe("provider-request-123");
    expect((await response.json()).id).toBe("msg_123");
    expect(lastUpstreamRequest.headers.get("x-api-key")).toBe(
      "sk-ant-real-key",
    );
    expect(lastUpstreamRequest.headers.get("authorization")).toBeNull();
    expect(lastUpstreamRequest.headers.get("anthropic-version")).toBe(
      "2023-06-01",
    );
    expect(lastUpstreamRequest.headers.get("cf-connecting-ip")).toBeNull();
    expect(lastUpstreamRequest.headers.get("x-forwarded-for")).toBeNull();
    expect(lastUpstreamRequest.headers.get("x-untrusted")).toBeNull();
  });

  it("rejects expired token even when within MAX_TOKEN_AGE_SECONDS", async () => {
    const now = Math.floor(Date.now() / 1000);
    const token = await createSignedJwt(
      validPayload({ iat: now - 600, exp: now - 300 }),
    );
    mockAll(200, { ok: true });

    const request = new Request("https://proxy.example.com/v1/messages", {
      method: "POST",
      headers: { "x-api-key": token, "Content-Type": "application/json" },
      body: JSON.stringify({}),
    });
    const ctx = createExecutionContext();
    const response = await worker.fetch(request, testEnv(), ctx);
    await waitOnExecutionContext(ctx);

    expect(response.status).toBe(401);
    expect((await response.json()).error).toBe("invalid_authentication");
  });
});

describe("token budget and rate limiting", () => {
  it("rejects when budget exhausted", async () => {
    const token = await createSignedJwt(validPayload());
    mockAll();

    const request = new Request("https://proxy.example.com/v1/messages", {
      method: "POST",
      headers: { "x-api-key": token, "Content-Type": "application/json" },
      body: JSON.stringify({}),
    });
    const ctx = createExecutionContext();
    const response = await worker.fetch(
      request,
      testEnv({
        TOKEN_BUCKET: mockTokenBucket({
          allowed: false,
          error: "budget_exhausted",
        }),
      }),
      ctx,
    );
    await waitOnExecutionContext(ctx);

    expect(response.status).toBe(429);
    expect((await response.json()).error).toBe("budget_exhausted");
    expect(response.headers.get("Retry-After")).toBeNull();
  });

  it("rejects with Retry-After when rate limited", async () => {
    const token = await createSignedJwt(validPayload());
    mockAll();

    const request = new Request("https://proxy.example.com/v1/messages", {
      method: "POST",
      headers: { "x-api-key": token, "Content-Type": "application/json" },
      body: JSON.stringify({}),
    });
    const ctx = createExecutionContext();
    const response = await worker.fetch(
      request,
      testEnv({
        TOKEN_BUCKET: mockTokenBucket({
          allowed: false,
          error: "rate_limited",
        }),
      }),
      ctx,
    );
    await waitOnExecutionContext(ctx);

    expect(response.status).toBe(429);
    expect((await response.json()).error).toBe("rate_limited");
    expect(response.headers.get("Retry-After")).toBe("1");
  });
});
