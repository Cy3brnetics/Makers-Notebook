# Maker's Notebook server

The server is optional. It does three jobs:

- serves the browser version (PWA);
- is the sync hub for desktop apps (ADR 0017);
- streams serial ports on its machine to browsers.

It is one static binary (`crates/mn-server`) in a `scratch` image for `linux/amd64` and `linux/arm64`.

```sh
docker buildx build -f docker/Dockerfile --platform linux/amd64,linux/arm64 -t makers-notebook-server .
docker compose -f docker/compose.yaml up -d
docker compose -f docker/compose.yaml logs notebook   # shows the first-run setup code
```

To build multi-arch output in one command, Docker needs a `docker-container` builder (`docker buildx create --use`). Building one platform at a time with `--load` works on the default builder.

**First run:** open `MN_PUBLIC_URL` and enter the setup code from the log to create the admin account. Alternatively:

```sh
docker exec -it <container> /mn-server user add ada --role admin
```

## Security: what it does and doesn't do

- **No TLS.** The server speaks plain HTTP. Beyond localhost, put HTTPS in front of it: a reverse proxy (Caddy, nginx), Tailscale or WireGuard. Passkeys need HTTPS (or localhost) in the browser.
- **Passwords** are stored as Argon2id hashes in `/data/users.json` (mode 600). Five failed sign-ins for a name lock it for 10 minutes.
- **Sessions** use an HttpOnly, SameSite=Lax cookie. State-changing requests also need an `X-MN-CSRF` header, which other sites can't send. Sessions are kept in memory, so restarting the server signs everyone out.
- **Device tokens** for sync are random 256-bit values. Only their SHA-256 hash is stored, and the token is shown once.
- **OIDC** uses the authorization-code flow with PKCE and a nonce, and checks the signed ID token. New single-sign-on users get `MN_OIDC_ROLE` (default Guest).
- **Project files** are stored as plain files under `/data/projects/<id>/files`, so whoever runs the server can read them. Notes encrypted in the desktop app stay encrypted there.
- **Roles:**

| Role | Can do |
| :--- | :--- |
| Admin | Everything, including users and writing to serial ports |
| Maker | Edit files, sync, monitor serial ports |
| Guest | Read only |

These measures were checked by the automated tests in `crates/mn-server/src/tests.rs` and `tests/web/run.mjs`. There has been no external security review.

## Measured

| | amd64 |
| :--- | :--- |
| Image | 48 MB |
| Binary | 10 MB, static |
| Idle memory | about 13 MB |

The spec's 35 MB image target is missed because the browser client bundles the CAD WebAssembly modules (OpenSCAD, OCCT), which come to about 30 MB. The arm64 binary is cross-compiled, and that image was not run on arm64 hardware here.

## Serial ports

To give the container a serial port, pass the device through and add its group by number:

```yaml
devices: ["/dev/ttyACM0:/dev/ttyACM0"]
group_add: ["986"]   # stat -c %g /dev/ttyACM0
```
