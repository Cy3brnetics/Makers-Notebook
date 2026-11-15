// Which backend the browser version talks to: the optional server (same
// origin, /api) or files stored in this browser (OPFS).

export interface Health {
  name: string;
  version: string;
  setup_needed: boolean;
  auth: { password: boolean; passkey: boolean; oidc: boolean };
}
export interface Me {
  name: string;
  role: "admin" | "maker" | "guest";
  passkeys: number;
}

export const backend: { mode: "server" | "local"; health: Health | null; me: Me | null; offline: boolean } = {
  mode: "local",
  health: null,
  me: null,
  offline: false,
};

export async function detectBackend(): Promise<void> {
  try {
    const r = await fetch("/api/health", { cache: "no-store" });
    const h = r.ok ? ((await r.json()) as Health) : null;
    if (h?.name === "maker-notebook-server") {
      backend.mode = "server";
      backend.health = h;
      const m = await fetch("/api/me", { cache: "no-store" });
      backend.me = m.ok ? ((await m.json()) as Me) : null;
      return;
    }
  } catch {
    // Network error: a server-hosted PWA started offline, or a static host.
    backend.offline = navigator.onLine === false;
  }
  backend.mode = "local";
}

/** JSON request to the server API (cookie session + CSRF header). */
export async function serverJson<T>(method: string, path: string, body?: unknown): Promise<T> {
  const r = await fetch(path, {
    method,
    headers: { "content-type": "application/json", "x-mn-csrf": "1" },
    body: body === undefined ? undefined : JSON.stringify(body),
    credentials: "same-origin",
  });
  const text = await r.text();
  const v = text ? JSON.parse(text) : null;
  if (!r.ok) throw (v && typeof v.error === "string" ? v.error : `HTTP ${r.status}`) as string;
  return v as T;
}

// ---- passkeys: webauthn-rs JSON ↔ WebAuthn API (base64url ↔ ArrayBuffer)

const b64uToBuf = (s: string): ArrayBuffer => {
  const b = atob(s.replace(/-/g, "+").replace(/_/g, "/") + "===".slice((s.length + 3) % 4));
  const u = new Uint8Array(b.length);
  for (let i = 0; i < b.length; i++) u[i] = b.charCodeAt(i);
  return u.buffer;
};
const bufToB64u = (b: ArrayBuffer | null): string | null => {
  if (!b) return null;
  let s = "";
  for (const c of new Uint8Array(b)) s += String.fromCharCode(c);
  return btoa(s).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
};

type Pk = Record<string, unknown>;

export async function passkeyRegister(): Promise<number> {
  const ccr = await serverJson<{ publicKey: Pk }>("POST", "/api/passkey/register/start");
  const pk = ccr.publicKey as Pk & { challenge: string; user: Pk & { id: string }; excludeCredentials?: (Pk & { id: string })[] };
  const options: CredentialCreationOptions = {
    publicKey: {
      ...(pk as unknown as PublicKeyCredentialCreationOptions),
      challenge: b64uToBuf(pk.challenge),
      user: { ...(pk.user as unknown as PublicKeyCredentialUserEntity), id: b64uToBuf(pk.user.id) },
      excludeCredentials: (pk.excludeCredentials ?? []).map((c) => ({ ...(c as unknown as PublicKeyCredentialDescriptor), id: b64uToBuf(c.id) })),
    },
  };
  const cred = (await navigator.credentials.create(options)) as PublicKeyCredential | null;
  if (!cred) throw "No passkey was created";
  const resp = cred.response as AuthenticatorAttestationResponse;
  const body = {
    id: cred.id,
    rawId: bufToB64u(cred.rawId),
    type: cred.type,
    extensions: cred.getClientExtensionResults?.() ?? {},
    response: {
      attestationObject: bufToB64u(resp.attestationObject),
      clientDataJSON: bufToB64u(resp.clientDataJSON),
      transports: resp.getTransports?.() ?? [],
    },
  };
  const r = await serverJson<{ passkeys: number }>("POST", "/api/passkey/register/finish", body);
  return r.passkeys;
}

export async function passkeyLogin(name: string): Promise<Me> {
  const s = await serverJson<{ id: string; options: { publicKey: Pk & { challenge: string; allowCredentials?: (Pk & { id: string })[] } } }>("POST", "/api/passkey/login/start", { name });
  const pk = s.options.publicKey;
  const cred = (await navigator.credentials.get({
    publicKey: {
      ...(pk as unknown as PublicKeyCredentialRequestOptions),
      challenge: b64uToBuf(pk.challenge),
      allowCredentials: (pk.allowCredentials ?? []).map((c) => ({ ...(c as unknown as PublicKeyCredentialDescriptor), id: b64uToBuf(c.id) })),
    },
  })) as PublicKeyCredential | null;
  if (!cred) throw "Sign-in was cancelled";
  const resp = cred.response as AuthenticatorAssertionResponse;
  const credential = {
    id: cred.id,
    rawId: bufToB64u(cred.rawId),
    type: cred.type,
    extensions: cred.getClientExtensionResults?.() ?? {},
    response: {
      authenticatorData: bufToB64u(resp.authenticatorData),
      clientDataJSON: bufToB64u(resp.clientDataJSON),
      signature: bufToB64u(resp.signature),
      userHandle: bufToB64u(resp.userHandle),
    },
  };
  return serverJson<Me>("POST", "/api/passkey/login/finish", { id: s.id, credential });
}
