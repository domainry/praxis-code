export class TokenBucket {
  constructor(state) {
    this.state = state;
    this.count = 0;
    this.timestamps = [];
    this.initialized = false;
  }

  async initialize() {
    if (this.initialized) return;
    const stored = await this.state.storage.get("count");
    if (stored !== undefined) this.count = stored;
    this.initialized = true;
  }

  async fetch(request) {
    await this.initialize();

    const url = new URL(request.url);
    if (url.pathname === "/check") {
      const { maxRequests, ratePerSecond } = await request.json();

      if (this.count >= maxRequests) {
        return Response.json({ allowed: false, error: "budget_exhausted" });
      }

      const now = Date.now();
      this.timestamps = this.timestamps.filter((t) => now - t < 1000);
      if (this.timestamps.length >= ratePerSecond) {
        return Response.json(
          { allowed: false, error: "rate_limited" },
          { headers: { "Retry-After": "1" } },
        );
      }

      this.count++;
      this.timestamps.push(now);
      await this.state.storage.put("count", this.count);

      return Response.json({
        allowed: true,
        remaining: maxRequests - this.count,
      });
    }

    return Response.json({ error: "not found" }, { status: 404 });
  }
}

const ALLOWED_METHODS = new Set(["GET", "POST", "PUT", "PATCH", "DELETE"]);
const AUTH_TOKEN_MAX_BYTES = 16 * 1024;
const CLOCK_SKEW_SECONDS = 30;
const DEFAULT_MAX_TOKEN_AGE_SECONDS = 1200;
const DEFAULT_MAX_TOKEN_LIFETIME_SECONDS = 600;
const MAX_PROVIDER_BODY_BYTES = 4 * 1024 * 1024;
const MAX_PROVIDER_CREDENTIAL_BYTES = 16 * 1024;
const CONFIGURABLE_UPSTREAM_METHODS = new Set([
  "GET",
  "POST",
  "PUT",
  "PATCH",
  "DELETE",
]);
const FORBIDDEN_FORWARDED_HEADERS = new Set([
  "authorization",
  "proxy-authorization",
  "x-api-key",
  "dpop",
  "cookie",
  "host",
  "origin",
  "referer",
  "forwarded",
  "x-forwarded-for",
  "x-forwarded-host",
  "x-forwarded-proto",
  "cf-connecting-ip",
  "connection",
  "content-length",
  "transfer-encoding",
]);
const FORBIDDEN_AUTH_TARGET_HEADERS = new Set([
  "proxy-authorization",
  "dpop",
  "cookie",
  "host",
  "origin",
  "referer",
  "forwarded",
  "x-forwarded-for",
  "x-forwarded-host",
  "x-forwarded-proto",
  "cf-connecting-ip",
  "connection",
  "content-length",
  "transfer-encoding",
]);
const DEFAULT_UPSTREAM_HEADERS = new Set(["accept", "content-type"]);

export default {
  async fetch(request, env) {
    if (request.headers.has("Origin")) {
      return jsonResponse(403, "browser_origin_forbidden");
    }
    if (request.headers.has("Cookie")) {
      return jsonResponse(400, "ambient_credentials_forbidden");
    }
    if (!ALLOWED_METHODS.has(request.method)) {
      return jsonResponse(405, "method_not_allowed", {
        Allow: [...ALLOWED_METHODS].join(", "),
      });
    }

    const credential = readOidcCredential(request.headers);
    if (!credential.ok) {
      return jsonResponse(401, "invalid_authentication");
    }

    const result = await verifyOidcToken(credential.token, env);
    if (!result.valid) {
      return jsonResponse(401, "invalid_authentication");
    }

    let upstream;
    try {
      upstream = upstreamConfiguration(env);
    } catch {
      return jsonResponse(503, "proxy_configuration_invalid");
    }
    const incoming = new URL(request.url);
    if (
      !upstream.allowedMethods.has(request.method) ||
      !upstream.allowedPaths.has(incoming.pathname) ||
      incoming.search
    ) {
      return jsonResponse(403, "upstream_scope_forbidden");
    }
    let providerBody;
    if (request.method !== "GET") {
      if (request.headers.get("Content-Type") !== "application/json") {
        return jsonResponse(415, "invalid_content_type");
      }
      providerBody = await request.arrayBuffer();
      if (
        providerBody.byteLength === 0 ||
        providerBody.byteLength > MAX_PROVIDER_BODY_BYTES
      ) {
        return jsonResponse(413, "invalid_body_size");
      }
    }

    // Check rate limit and budget via Durable Object
    let bucketCheck;
    try {
      bucketCheck = await checkTokenBucket(result.jti, env);
    } catch {
      return jsonResponse(503, "rate_limit_unavailable");
    }
    if (!bucketCheck.allowed) {
      if (bucketCheck.error === "rate_limited") {
        return jsonResponse(429, "rate_limited", { "Retry-After": "1" });
      }
      return jsonResponse(429, "budget_exhausted");
    }

    try {
      const upstreamUrl = new URL(incoming.pathname, upstream.base);
      if (upstreamUrl.origin !== upstream.base.origin) {
        return jsonResponse(400, "invalid_request");
      }
      const headers = copyAllowedUpstreamHeaders(request.headers, upstream.allowedHeaders);
      headers.set(upstream.authHeader, upstream.authValue);
      const response = await fetch(upstreamUrl, {
        method: request.method,
        headers,
        body: providerBody,
        redirect: "manual",
      });
      return new Response(response.body, {
        status: response.status,
        headers: safeUpstreamResponseHeaders(response.headers),
      });
    } catch {
      return jsonResponse(502, "upstream_unavailable");
    }
  },
};

// --- Token bucket (Durable Object) ---

async function checkTokenBucket(jti, env) {
  const maxRequests = positiveInteger(env.MAX_REQUESTS_PER_TOKEN, 200, 1_000_000);
  const ratePerSecond = positiveInteger(env.RATE_LIMIT_PER_SECOND, 2, 10_000);

  const id = env.TOKEN_BUCKET.idFromName(jti);
  const stub = env.TOKEN_BUCKET.get(id);

  const resp = await stub.fetch("https://bucket/check", {
    method: "POST",
    body: JSON.stringify({ maxRequests, ratePerSecond }),
  });

  if (!resp.ok) {
    throw new Error("token bucket unavailable");
  }
  const result = await resp.json();
  if (result?.allowed === true) {
    return result;
  }
  if (
    result?.allowed === false &&
    ["rate_limited", "budget_exhausted"].includes(result.error)
  ) {
    return result;
  }
  throw new Error("token bucket returned an invalid decision");
}

// --- OIDC JWT verification using Web Crypto API ---

let jwksCache = null;
let jwksCacheTime = 0;
let jwksCacheIssuer = null;
const JWKS_CACHE_TTL_MS = 60 * 60 * 1000; // 1 hour

async function fetchJwks(issuer) {
  const now = Date.now();
  if (
    jwksCache &&
    jwksCacheIssuer === issuer &&
    now - jwksCacheTime < JWKS_CACHE_TTL_MS
  ) {
    return jwksCache;
  }

  const issuerUrl = exactHttpsOrigin(issuer, "OIDC issuer");
  const wellKnownUrl = `${issuerUrl.origin}/.well-known/openid-configuration`;
  const configResp = await fetch(wellKnownUrl);
  if (!configResp.ok) {
    throw new Error("OIDC discovery unavailable");
  }
  const config = await configResp.json();
  if (config.issuer !== issuerUrl.origin) {
    throw new Error("OIDC discovery issuer mismatch");
  }
  const jwksUrl = new URL(config.jwks_uri);
  if (jwksUrl.protocol !== "https:" || jwksUrl.origin !== issuerUrl.origin) {
    throw new Error("OIDC JWKS endpoint is not trusted");
  }

  const jwksResp = await fetch(jwksUrl);
  if (!jwksResp.ok) {
    throw new Error("OIDC JWKS unavailable");
  }

  const document = await jwksResp.json();
  if (!Array.isArray(document.keys) || document.keys.length > 32) {
    throw new Error("OIDC JWKS is invalid");
  }
  jwksCache = document;
  jwksCacheTime = now;
  jwksCacheIssuer = issuer;
  return jwksCache;
}

function base64UrlDecode(str) {
  if (
    typeof str !== "string" ||
    !/^[A-Za-z0-9_-]+$/.test(str) ||
    str.length % 4 === 1
  ) {
    throw new Error("invalid base64url");
  }
  const normalized = str.replace(/-/g, "+").replace(/_/g, "/");
  const padded = normalized.padEnd(
    normalized.length + ((4 - (normalized.length % 4)) % 4),
    "=",
  );
  const binary = atob(padded);
  return Uint8Array.from(binary, (c) => c.charCodeAt(0));
}

function decodeJwtPart(b64url) {
  return JSON.parse(new TextDecoder().decode(base64UrlDecode(b64url)));
}

const ALG_MAP = {
  RS256: { name: "RSASSA-PKCS1-v1_5", hash: "SHA-256" },
};

async function verifyOidcToken(token, env) {
  try {
    if (token.length > AUTH_TOKEN_MAX_BYTES) {
      return { valid: false };
    }
    const parts = token.split(".");
    if (parts.length !== 3) {
      return { valid: false };
    }

    const [headerB64, payloadB64, sigB64] = parts;
    const header = decodeJwtPart(headerB64);
    const payload = decodeJwtPart(payloadB64);
    if (
      header.typ !== "JWT" ||
      typeof header.kid !== "string" ||
      header.kid.length < 1 ||
      header.kid.length > 256 ||
      !(header.alg in ALG_MAP)
    ) {
      return { valid: false };
    }

    const now = Math.floor(Date.now() / 1000);
    if (
      !integerClaim(payload.exp) ||
      !integerClaim(payload.iat) ||
      !integerClaim(payload.nbf) ||
      payload.exp <= now - CLOCK_SKEW_SECONDS ||
      payload.iat > now + CLOCK_SKEW_SECONDS ||
      payload.nbf > now + CLOCK_SKEW_SECONDS
    ) {
      return { valid: false };
    }
    const maxAge = positiveInteger(
      env.MAX_TOKEN_AGE_SECONDS,
      DEFAULT_MAX_TOKEN_AGE_SECONDS,
      3600,
    );
    const maxLifetime = positiveInteger(
      env.MAX_TOKEN_LIFETIME_SECONDS,
      DEFAULT_MAX_TOKEN_LIFETIME_SECONDS,
      3600,
    );
    if (now - payload.iat > maxAge || payload.exp - payload.iat > maxLifetime) {
      return { valid: false };
    }

    const expectedIssuer = exactHttpsOrigin(env.OIDC_ISSUER, "OIDC issuer").origin;
    if (
      payload.iss !== expectedIssuer ||
      typeof env.OIDC_AUDIENCE !== "string" ||
      !env.OIDC_AUDIENCE
    ) {
      return { valid: false };
    }
    const audiences = Array.isArray(payload.aud) ? payload.aud : [payload.aud];
    if (
      !audiences.every((audience) => typeof audience === "string") ||
      !audiences.includes(env.OIDC_AUDIENCE)
    ) {
      return { valid: false };
    }
    if (
      !boundedIdentifier(payload.jti, 256) ||
      !boundedIdentifier(payload.sub, 512) ||
      !boundedIdentifier(payload.repository, 256) ||
      !payload.sub.startsWith(`repo:${payload.repository}:`)
    ) {
      return { valid: false };
    }

    const allowedRepositories = configuredValues(env.ALLOWED_REPOS);
    if (
      allowedRepositories.length === 0 ||
      !allowedRepositories.includes(payload.repository)
    ) {
      return { valid: false };
    }

    if (env.ALLOWED_REFS) {
      const allowed = configuredValues(env.ALLOWED_REFS);
      if (!allowed.includes(payload.ref)) {
        return { valid: false };
      }
    }

    const jwks = await fetchJwks(env.OIDC_ISSUER);
    let jwk = jwks.keys.find((k) => k.kid === header.kid);
    if (!jwk) {
      jwksCache = null;
      const refreshed = await fetchJwks(env.OIDC_ISSUER);
      jwk = refreshed.keys.find((k) => k.kid === header.kid);
      if (!jwk) {
        return { valid: false };
      }
    }
    if (
      jwk.use !== "sig" ||
      jwk.alg !== header.alg ||
      jwk.kid !== header.kid ||
      jwk.kty !== "RSA"
    ) {
      return { valid: false };
    }

    const sigResult = await verifySignature(
      header,
      jwk,
      headerB64,
      payloadB64,
      sigB64,
    );
    if (!sigResult.valid) return sigResult;

    return { valid: true, jti: payload.jti };
  } catch {
    return { valid: false };
  }
}

async function verifySignature(header, jwk, headerB64, payloadB64, sigB64) {
  const alg = ALG_MAP[header.alg];
  if (!alg) {
    return { valid: false };
  }

  const keyAlgorithm = { name: alg.name, hash: alg.hash };

  const cryptoKey = await crypto.subtle.importKey(
    "jwk",
    jwk,
    keyAlgorithm,
    false,
    ["verify"],
  );

  const data = new TextEncoder().encode(`${headerB64}.${payloadB64}`);
  const signature = base64UrlDecode(sigB64);

  const valid = await crypto.subtle.verify(
    alg.name,
    cryptoKey,
    signature,
    data,
  );
  if (!valid) {
    return { valid: false };
  }

  return { valid: true };
}

// --- Helpers ---

function jsonResponse(status, code, extraHeaders = {}) {
  return new Response(JSON.stringify({ error: code }), {
    status,
    headers: secureResponseHeaders({
      "Content-Type": "application/json; charset=utf-8",
      ...extraHeaders,
    }),
  });
}

function readOidcCredential(headers) {
  const apiKey = headers.get("x-api-key");
  const authorization = headers.get("Authorization");
  if ((apiKey && authorization) || (!apiKey && !authorization)) {
    return { ok: false };
  }
  const token = apiKey || authorization?.match(/^Bearer ([^\s,]+)$/)?.[1];
  if (
    !token ||
    token.length > AUTH_TOKEN_MAX_BYTES ||
    token !== token.trim() ||
    token.includes(",")
  ) {
    return { ok: false };
  }
  return { ok: true, token };
}

function upstreamConfiguration(env) {
  const base = exactHttpsOrigin(env.UPSTREAM_URL, "upstream URL");
  if (typeof env.UPSTREAM_API_KEY !== "string" || !env.UPSTREAM_API_KEY) {
    throw new Error("upstream credential is missing");
  }
  if (
    env.UPSTREAM_API_KEY.length > MAX_PROVIDER_CREDENTIAL_BYTES ||
    /[\u0000-\u001f\u007f]/.test(env.UPSTREAM_API_KEY)
  ) {
    throw new Error("upstream credential is invalid");
  }
  const authHeader = (env.UPSTREAM_AUTH_HEADER || "Authorization").toLowerCase();
  if (
    !/^[a-z0-9-]+$/.test(authHeader) ||
    FORBIDDEN_AUTH_TARGET_HEADERS.has(authHeader)
  ) {
    throw new Error("upstream auth header is invalid");
  }
  const allowedHeaders = new Set(DEFAULT_UPSTREAM_HEADERS);
  for (const name of configuredValues(env.UPSTREAM_ALLOWED_HEADERS || "")) {
    const normalized = name.toLowerCase();
    if (
      !/^[a-z0-9-]+$/.test(normalized) ||
      FORBIDDEN_FORWARDED_HEADERS.has(normalized) ||
      normalized === authHeader
    ) {
      throw new Error("upstream allowed header is invalid");
    }
    allowedHeaders.add(normalized);
  }
  const allowedMethods = new Set(configuredValues(env.UPSTREAM_ALLOWED_METHODS));
  if (
    allowedMethods.size === 0 ||
    [...allowedMethods].some((method) => !CONFIGURABLE_UPSTREAM_METHODS.has(method))
  ) {
    throw new Error("upstream allowed methods are invalid");
  }
  const allowedPaths = new Set(configuredValues(env.UPSTREAM_ALLOWED_PATHS));
  if (
    allowedPaths.size === 0 ||
    [...allowedPaths].some(
      (path) =>
        !path.startsWith("/") ||
        path.startsWith("//") ||
        path.includes("..") ||
        path.includes("?") ||
        path.includes("#"),
    )
  ) {
    throw new Error("upstream allowed paths are invalid");
  }
  const authPrefix = env.UPSTREAM_AUTH_PREFIX || "";
  if (
    typeof authPrefix !== "string" ||
    authPrefix.length > 256 ||
    /[\u0000-\u001f\u007f]/.test(authPrefix)
  ) {
    throw new Error("upstream auth prefix is invalid");
  }
  const authValue = `${authPrefix}${env.UPSTREAM_API_KEY}`;
  new Headers([[authHeader, authValue]]);
  return {
    base,
    authHeader,
    authValue,
    allowedHeaders,
    allowedMethods,
    allowedPaths,
  };
}

function copyAllowedUpstreamHeaders(headers, allowed) {
  const result = new Headers();
  for (const name of allowed) {
    const value = headers.get(name);
    if (value !== null) result.set(name, value);
  }
  return result;
}

function safeUpstreamResponseHeaders(headers) {
  const result = secureResponseHeaders();
  for (const [name, value] of headers) {
    const normalized = name.toLowerCase();
    if (
      ["content-type", "retry-after", "x-request-id", "request-id"].includes(normalized) ||
      normalized.startsWith("x-ratelimit-") ||
      normalized.startsWith("anthropic-ratelimit-") ||
      ["openai-request-id", "openai-processing-ms", "openai-version"].includes(
        normalized,
      )
    ) {
      result.set(name, value);
    }
  }
  return result;
}

function secureResponseHeaders(initial = {}) {
  const headers = new Headers(initial);
  headers.set("Cache-Control", "no-store");
  headers.set("Content-Security-Policy", "default-src 'none'; frame-ancestors 'none'");
  headers.set("Permissions-Policy", "interest-cohort=()");
  headers.set("Referrer-Policy", "no-referrer");
  headers.set("X-Content-Type-Options", "nosniff");
  return headers;
}

function exactHttpsOrigin(value, name) {
  if (typeof value !== "string" || !value || value !== value.trim()) {
    throw new Error(`${name} is invalid`);
  }
  const parsed = new URL(value);
  if (
    parsed.protocol !== "https:" ||
    parsed.username ||
    parsed.password ||
    parsed.pathname !== "/" ||
    parsed.search ||
    parsed.hash ||
    parsed.origin !== value
  ) {
    throw new Error(`${name} must be an exact HTTPS origin`);
  }
  return parsed;
}

function integerClaim(value) {
  return Number.isSafeInteger(value) && value > 0;
}

function boundedIdentifier(value, maxBytes) {
  return (
    typeof value === "string" &&
    value.length > 0 &&
    new TextEncoder().encode(value).length <= maxBytes &&
    !/[\u0000-\u001f\u007f]/.test(value)
  );
}

function configuredValues(value) {
  if (typeof value !== "string") throw new Error("configuration is invalid");
  const values = value.split(",").map((item) => item.trim()).filter(Boolean);
  if (new Set(values).size !== values.length) {
    throw new Error("configuration contains duplicates");
  }
  return values;
}

function positiveInteger(value, fallback, maximum) {
  const parsed = value === undefined ? fallback : Number(value);
  if (!Number.isSafeInteger(parsed) || parsed <= 0 || parsed > maximum) {
    throw new Error("numeric configuration is invalid");
  }
  return parsed;
}
