# Private plugin registry

Build the CLI with `cargo build --locked -p mn-plugins --bin plugin-registry`. The build places the executable in the Cargo target directory under `debug/`. Add that directory to `PATH` for the commands below. In a trusted release job, mount a CI OpenSSH signing key from the secret store and run the following command. Give the job write access to the registry directory and keep the key outside both the source and registry directories.

```sh
plugin-registry publish "$PLUGIN_DIR" "$REGISTRY_ROOT" "$CI_KEY_FILE"
```

The job validates the packaged snapshot against the plugin manifest and capability rules. On success it writes a version directory containing the bundle, a SHA-256 attestation, and an SSHSIG signature scoped to `maker-plugin-ci-v1`. The attestation covers manifest validation only. Publish a new version for changed bytes.

Consumers can mount the directory read-only. To host the same files over HTTPS, the supplied Caddyfile configures a static file server with HTTP Basic authentication. Set REGISTRY_HOST, REGISTRY_ROOT, REGISTRY_USER and REGISTRY_PASSWORD_HASH (a Caddy password hash). Give the server read access to all three files and directory traversal permission through each version directory, including when the server runs as a different user from the release job. Mount the registry read-only for the server. The serving root should contain only release files.

For an HTTPS registry, copy the three files for a known release into a local cache. Set `REGISTRY_URL` to the HTTPS origin and store the registry credentials in a mode-0600 netrc file. If the server uses a private CA, set `CURL_CA_BUNDLE` to its independently obtained PEM root certificate before downloading.

```sh
set -eu
id=pin-map
version=0.1.0
mkdir -p "$CACHE/$id/$version"
for file in plugin.bundle attestation.json attestation.sig; do
    curl --fail --proto '=https' --netrc-file "$NETRC_FILE" \
        "$REGISTRY_URL/$id/$version/$file" -o "$CACHE/$id/$version/$file"
done
```

Set `PROJECT` to an existing project directory. Import from the mount or cache using a public key obtained independently from the registry operator:

```sh
plugin-registry import "$CACHE" "$id" "$version" "$PINNED_CI_PUBLIC_KEY" "$PROJECT"
```

Import verifies the signature, release coordinates and digest offline, validates the unpacked manifest, and installs into the project's plugin folder. Existing installations are refused. Open the Plugins column to review the files and grant capabilities through the usual approval flow.
