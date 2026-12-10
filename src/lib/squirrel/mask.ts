// Same rule as crates/mn-squirrel/src/model.rs `is_secret_key`.
export function isSecretKey(key: string): boolean {
  const k = key.toUpperCase();
  return ["KEY", "TOKEN", "SECRET", "PASS", "CREDENTIAL", "AUTH", "PRIVATE"].some((w) => k.includes(w));
}
